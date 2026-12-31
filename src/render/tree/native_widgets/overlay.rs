//! Use the overlay's own silhouette for its outer frame. A title, footer or
//! copy action keeps the exact glyphs and hit regions laid out by Frame.
use super::{Control, colors, frames};
use crate::core::node::{NodeId, NodeKind, NodeTree};
use crate::host::{NativePrimitive, NativeRect, PresentationFrame};
use crate::overlay::OverlayLayer;
use crate::render::tree::{native_geometry::chrome_rect, surfaces::overlay_key};
use crate::style::{BorderEdges, BorderStyle, Color, Edge};
use crate::widgets::internal::{
    FrameLabelEdge, FrameNode, LaidOutLabelPiece, layout_plain_label_row,
};
use crate::widgets::toast::COPY_GLYPH;
use std::ops::Range;

pub(super) fn collect(
    tree: &NodeTree,
    focused: Option<NodeId>,
    frame: &PresentationFrame<'_>,
    output: &mut [super::super::NativeDrawing],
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
        {
            continue;
        }
        let mut paint = Control::new(tree, node, focused, frame, output, bounds);
        let start = paint.output.len();
        let radius = surface.corner_radius;
        paint.rect = paint.translated(
            node.rect,
            node.rect.inset(panel.decoration_outside_padding()),
        );
        let body = paint.outline(panel, radius, Some(overlay.layer), Heading::None);
        paint.rect = rect;
        if let Some((_, radius, _)) = body.filter(|&(r, radius, _)| {
            frames::decorations(&mut paint, panel, r, radius, start).is_some()
        }) {
            output[index].square_contour = radius == 0.;
        } else {
            // An overlap or unsupported edge keeps the entire original paint.
            paint.output.truncate(start);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Heading {
    None,
    Joined,
    GlyphCaps,
    Detached,
}

struct Thumb {
    edge: Edge,
    range: Range<f32>,
    color: Color,
}

struct Outline {
    body: NativeRect,
    stroke_rect: NativeRect,
    ink: Color,
    paper: Color,
    radius: f32,
    weight: f32,
    double: bool,
    dash: Option<(f32, f32)>,
    joined: bool,
    overlay: bool,
}

impl Control<'_, '_> {
    fn relative_cell(&self, x: u16, y: u16) -> Option<crate::host::CellRef<'_>> {
        self.at(
            self.rect.x + (f32::from(x) + 0.5) * self.cw,
            self.rect.y + (f32::from(y) + 0.5) * self.ch,
        )
    }

    pub(super) fn outline(
        &mut self,
        panel: &FrameNode,
        radius: f32,
        layer: Option<OverlayLayer>,
        heading: Heading,
    ) -> Option<(NativeRect, f32, bool)> {
        let r = self.rect;
        let w = (r.width / self.cw).round() as u16;
        let h = (r.height / self.ch).round() as u16;
        let decorated = |edge| frames::border_decoration(panel, edge);
        let content = panel.has_header && !decorated(Edge::Top);
        if w < 3
            || h < 3
            || !panel.border
            || panel.border_edges != BorderEdges::All
            || !panel.tab_titles.is_empty()
            || panel.border_gradient.is_some()
            || panel.compact
            || (panel.has_header && panel.header.has_labels())
            || (content && (panel.header.padding.left != 0 || panel.header.padding.right != 0))
        {
            return None;
        }

        // A content header owns its cells between the two corners. A filled
        // top decoration may also occupy both corners (padded or half caps).
        let half_caps = panel.has_header
            && decorated(Edge::Top)
            && self.relative_cell(0, 0)?.symbol() == "▐"
            && self.relative_cell(w - 1, 0)?.symbol() == "▌";

        // Unlike a label, a live header stays in the cell layer. Insetting
        // an overlay's clip would cut off the top half of those glyphs.
        if layer.is_some() && (content || half_caps) {
            return None;
        }

        // Use the focused paint, validating exposed corners before replacing
        // any glyphs. An accent can occupy a whole edge including its ends.
        let mut corners = [
            (0, 0, Edge::Left, Edge::Top),
            (w - 1, 0, Edge::Right, Edge::Top),
            (0, h - 1, Edge::Left, Edge::Bottom),
            (w - 1, h - 1, Edge::Right, Edge::Bottom),
        ]
        .into_iter()
        .enumerate()
        .filter(|(_, (_, _, a, b))| !decorated(*a) && !decorated(*b));
        let (_, (x, y, _, _)) = corners.clone().next()?;
        let (ink, paper) = colors(self.relative_cell(x, y)?);
        ink.to_rgb()?;
        // A dashed rule and a solid one can use identical corners.
        let style = panel
            .focus_border_style()
            .filter(|_| self.focused)
            .unwrap_or(panel.border_style);
        let g = style.glyphs();
        let glyphs = [g.top_left, g.top_right, g.bottom_left, g.bottom_right];
        if !corners.all(|(i, (x, y, _, _))| {
            self.relative_cell(x, y)
                .is_some_and(|c| c.symbol() == glyphs[i] && colors(c).0 == ink)
        }) {
            return None;
        }
        let pixel = self.rule_width();
        let (weight, dashes) = match style {
            BorderStyle::Plain | BorderStyle::Rounded | BorderStyle::Double => (pixel, 0.),
            BorderStyle::Thick => (2. * pixel, 0.),
            BorderStyle::LightDoubleDashed => (pixel, 2.),
            BorderStyle::HeavyDoubleDashed => (2. * pixel, 2.),
            BorderStyle::LightTripleDashed => (pixel, 3.),
            BorderStyle::HeavyTripleDashed => (2. * pixel, 3.),
            BorderStyle::LightQuadrupleDashed => (pixel, 4.),
            BorderStyle::HeavyQuadrupleDashed => (2. * pixel, 4.),
            BorderStyle::Custom { .. } => return None,
        };
        let radius = if style == BorderStyle::Rounded {
            radius
        } else {
            0.
        };
        let mut thumbs = Vec::new();
        for (edge, glyph) in [(Edge::Left, g.left), (Edge::Right, g.right)] {
            if !decorated(edge) {
                self.edge(edge, glyph, &[], &mut thumbs)?;
            }
        }
        let mut rows = [Vec::new(), Vec::new()];
        for (row, (edge, kind, labels, glyph)) in [
            (Edge::Top, FrameLabelEdge::Header, &panel.header, g.top),
            (
                Edge::Bottom,
                FrameLabelEdge::Footer,
                &panel.footer,
                g.bottom,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            if row == 0 && content {
                continue;
            }
            if decorated(edge) {
                if labels.has_labels() {
                    return None;
                }
                continue;
            }
            let y = if row == 0 { 0 } else { h - 1 };
            let ranges = &mut rows[row];
            for slot in layout_plain_label_row(kind, labels, 1, i32::from(y), i32::from(w - 2)) {
                let mut range = w..0;
                for piece in slot.pieces {
                    let (x, width) = match piece {
                        LaidOutLabelPiece::Span { x, width, .. } => (x, width),
                        LaidOutLabelPiece::Ellipsis { x, .. } => (x, 1),
                        LaidOutLabelPiece::Padding { .. } => continue,
                    };
                    let x = u16::try_from(x).ok()?;
                    range.start = range.start.min(x);
                    range.end = range.end.max(x.checked_add(u16::try_from(width).ok()?)?);
                }
                if !range.is_empty() {
                    ranges.push(range);
                }
            }
            self.edge(edge, glyph, ranges, &mut thumbs)?;
            // A copyable toast puts a copy glyph in both the title suffix
            // and the right slot. Only the right slot is a click target.
            if layer == Some(OverlayLayer::Toast)
                && row == 0
                && let [.., title, action] = ranges.as_mut_slice()
                && self.relative_cell(action.start, 0)?.symbol() == COPY_GLYPH
                && self.relative_cell(title.end - 1, 0)?.symbol() == COPY_GLYPH
            {
                title.end -= 1;
                if title.end > title.start && self.relative_cell(title.end - 1, 0)?.symbol() == "─"
                {
                    title.end -= 1;
                }
                ranges.retain(|r| !r.is_empty());
            }
        }

        let joined = heading == Heading::Joined || (panel.has_header && !content && !half_caps);
        let centered = panel.centered_border && layer.is_none();
        // Box strokes extend inward. Include both rails when centering
        // a double border and keep a joined heading flush with the top.
        let depth = if style == BorderStyle::Double {
            3. * weight
        } else {
            weight
        };
        // Reserve half a thumb on either side while keeping the stroke
        // center and thumb center identical, including fractional scaling.
        let overhang = (self.cw * 0.2).round().min((self.cw - weight).max(0.));
        let spare = (self.cw - depth).max(0.);
        let (left, right) = if half_caps {
            // Both block glyphs split at the same pixel, rounding up for
            // odd widths. Align the outer rail to the painted half.
            let split = (self.cw * 0.5).round();
            (split.min(spare), (self.cw - split).min(spare))
        } else if centered {
            (spare * 0.5, spare * 0.5)
        } else if thumbs
            .iter()
            .any(|t| matches!(t.edge, Edge::Left | Edge::Right))
        {
            (overhang, overhang)
        } else {
            (0., 0.)
        };
        let inset = |edge, i: usize| {
            if centered && (edge == Edge::Bottom || !joined) {
                ((self.ch - depth) * 0.5).max(0.)
            } else if !rows[i].is_empty() {
                (self.ch * 0.5).floor()
            } else if thumbs.iter().any(|t| t.edge == edge) {
                overhang
            } else {
                0.
            }
        };
        // A detached bar needs clearance from both its own frame and the
        // frame above it in a stack. Use only space inside the border rows.
        let gap = if heading == Heading::Detached {
            (self.ch * 0.2)
                .round()
                .min((self.ch - radius - weight).max(0.))
        } else {
            0.
        };
        let top = if half_caps {
            // The whole header row is clipped away. Keep even the inner
            // rail of a double border straight below a short header.
            0.
        } else if content {
            (self.ch * 0.5).floor()
        } else {
            inset(Edge::Top, 0).max(gap)
        };
        let bottom = inset(Edge::Bottom, 1).max(gap);
        let body = NativeRect::new(
            r.x + left,
            r.y + top,
            r.width - left - right,
            r.height - top - bottom,
        );
        // A decoration replaces the entire rule. On a square edge, push
        // both rails of a double border (or the full thick stroke) past
        // the clip so a narrower accent cannot expose a second color.
        let mut stroke_rect = body;
        if dashes > 0. || matches!(style, BorderStyle::Thick | BorderStyle::Double) {
            let extend = |edge| if decorated(edge) { depth } else { 0. };
            let left = extend(Edge::Left);
            let top = if panel.has_header {
                0.
            } else {
                extend(Edge::Top)
            };
            stroke_rect.x -= left;
            stroke_rect.y -= top;
            stroke_rect.width += left + extend(Edge::Right);
            stroke_rect.height += top + extend(Edge::Bottom);
        }
        let outline = Outline {
            body,
            stroke_rect,
            ink,
            paper,
            radius,
            weight,
            double: style == BorderStyle::Double,
            dash: (dashes > 0.).then(|| {
                // Use the same physical pitch on both axes. The first
                // vertical dash touches a filled header from below.
                let pitch = (2. * self.cw.max(6.) / dashes).round();
                let top = if panel.has_header && decorated(Edge::Top) {
                    r.y + self.ch
                } else {
                    stroke_rect.y + weight
                };
                (pitch, top)
            }),
            // Glyph caps keep their own geometry, even when they touch the rule.
            joined: joined || (heading == Heading::GlyphCaps && dashes > 0.),
            overlay: layer.is_some(),
        };
        if layer.is_some() {
            self.output.push(NativePrimitive::Contour {
                rect: body,
                clip: self.clip,
            });
        }
        for (i, labels) in rows.iter().enumerate() {
            if i == 0 && panel.has_header {
                if content {
                    for x in [r.x, r.x + r.width - self.cw] {
                        let corner = NativeRect::new(x, r.y, self.cw, self.ch);
                        self.mask(corner, true);
                        self.band(&outline, corner, true);
                    }
                }
                continue;
            }
            self.label_row(&outline, i == 1, labels);
        }
        for x in [r.x, r.x + r.width - self.cw] {
            let strip = NativeRect::new(x, r.y + self.ch, self.cw, r.height - 2. * self.ch);
            self.mask(strip, true);
            self.band(&outline, strip, true);
        }
        for thumb in thumbs {
            let (rail, overhang) = if half_caps && matches!(thumb.edge, Edge::Left | Edge::Right) {
                let inset = if thumb.edge == Edge::Left {
                    left
                } else {
                    right
                };
                (depth, overhang.min(inset).min(spare - inset))
            } else {
                (if centered { depth } else { weight }, overhang)
            };
            let thickness = 2. * overhang + rail;
            let length = thumb.range.end - thumb.range.start;
            let rect = match thumb.edge {
                Edge::Left | Edge::Right => {
                    let x = if thumb.edge == Edge::Left {
                        body.x - overhang
                    } else {
                        body.x + body.width - rail - overhang
                    };
                    NativeRect::new(x, r.y + thumb.range.start, thickness, length)
                }
                Edge::Top | Edge::Bottom => {
                    let y = if thumb.edge == Edge::Top {
                        body.y - overhang
                    } else {
                        body.y + body.height - rail - overhang
                    };
                    NativeRect::new(r.x + thumb.range.start, y, length, thickness)
                }
            };
            self.output.push(NativePrimitive::Accent {
                rect,
                clip: self.clip,
                fill: thumb.color,
                radius: rect.width.min(rect.height) * 0.5,
            });
        }
        Some((body, radius, half_caps))
    }

    pub(super) fn mask(&mut self, rect: NativeRect, glyphs: bool) {
        if rect.width > 0. && rect.height > 0. {
            self.output.push(NativePrimitive::Mask {
                rect,
                clip: rect,
                glyphs,
            });
            // A standalone frame clears cells painted over its parent. A
            // promoted overlay already has the actual layers underneath.
            if self.backdrop != Color::Transparent {
                self.output.push(NativePrimitive::Box {
                    rect,
                    clip: rect,
                    fill: self.backdrop,
                    radius: 0.,
                    stroke: None,
                    replace: None,
                });
            }
        }
    }

    // Repaint only the edge cells. Filling the entire frame would cover
    // body highlights and images. A label interrupts the stroke, not the fill.
    fn band(&mut self, outline: &Outline, clip: NativeRect, line: bool) {
        let clip = clip.intersection(self.clip);
        if clip.width <= 0. || clip.height <= 0. {
            return;
        }
        let radius = if outline.joined && clip.y == self.rect.y {
            0.
        } else {
            outline.radius
        };
        // Glass hosts identify the panel fill by its original contour.
        // Only the stroke may extend beyond it to clear a decorated edge.
        let separate = line && (outline.dash.is_some() || outline.stroke_rect != outline.body);
        self.output.push(NativePrimitive::Box {
            rect: outline.body,
            clip,
            radius,
            fill: outline.paper,
            stroke: (line && !separate).then_some((outline.ink, outline.weight)),
            replace: None,
        });
        let clip = clip.intersection(outline.body);
        if line && let Some((pitch, top)) = outline.dash {
            self.dashed_band(outline, clip, pitch, top);
        } else if separate {
            self.output.push(NativePrimitive::Box {
                rect: outline.stroke_rect,
                clip,
                radius,
                fill: Color::Transparent,
                stroke: Some((outline.ink, outline.weight)),
                replace: None,
            });
        }
        if line && outline.double {
            let gap = 2. * outline.weight;
            let inner = outline.stroke_rect.inset(gap, gap);
            if inner.width > 0. && inner.height > 0. {
                self.output.push(NativePrimitive::Box {
                    rect: inner,
                    clip,
                    radius: (radius - gap).max(0.),
                    fill: Color::Transparent,
                    stroke: Some((outline.ink, outline.weight)),
                    replace: None,
                });
            }
        }
    }

    // Anchor every band to the whole edge, including strips split by
    // labels. The horizontal runs own the corners so no pixel is stroked twice.
    fn dashed_band(&mut self, outline: &Outline, clip: NativeRect, pitch: f32, top: f32) {
        let r = outline.stroke_rect;
        let w = outline.weight;
        let bottom = r.y + r.height - w;
        let right = r.x + r.width - w;
        for (vertical, edge) in [
            (false, NativeRect::new(r.x, r.y, r.width, w)),
            (false, NativeRect::new(r.x, bottom, r.width, w)),
            (true, NativeRect::new(r.x, top, w, bottom - top)),
            (true, NativeRect::new(right, top, w, bottom - top)),
        ] {
            let band = edge.intersection(clip);
            if band.width <= 0. || band.height <= 0. {
                continue;
            }
            let (origin, length, start, end) = if vertical {
                (edge.y, edge.height, band.y, band.y + band.height)
            } else {
                (edge.x, edge.width, band.x, band.x + band.width)
            };
            // Distribute the remainder between gaps, with a solid run
            // at both ends and boundaries snapped to physical pixels.
            let ink = if outline.joined && !vertical && edge.y == self.rect.y {
                length
            } else {
                (pitch * 0.6).round()
            };
            let gaps = ((length - ink) / pitch).round() as u32;
            let step = (length - ink) / gaps.max(1) as f32;
            let first = ((start - origin) / step.max(1.)).floor() as u32;
            for i in first.min(gaps)..=gaps {
                let at = (origin + i as f32 * step).round();
                let from = if i == 0 { origin } else { at };
                if from >= end {
                    break;
                }
                let to = if i == gaps { origin + length } else { at + ink };
                let run = if vertical {
                    NativeRect::new(edge.x, from, w, to - from)
                } else {
                    NativeRect::new(from, edge.y, to - from, w)
                };
                let clip = band.intersection(run);
                if clip.width > 0. && clip.height > 0. {
                    self.output.push(NativePrimitive::Box {
                        rect: r,
                        clip,
                        radius: 0.,
                        fill: Color::Transparent,
                        stroke: Some((outline.ink, w)),
                        replace: None,
                    });
                }
            }
        }
    }

    fn label_row(&mut self, outline: &Outline, footer: bool, labels: &[Range<u16>]) {
        let r = self.rect;
        let y = if footer {
            r.y + r.height - self.ch
        } else {
            r.y
        };
        let right = r.x + r.width;
        let ch = self.ch;
        let strip = |start: f32, end: f32| NativeRect::new(start, y, end - start, ch);
        // Restore the entire row before drawing gaps that span cell masks.
        let mut mask_start = r.x;
        for label in labels {
            let x = r.x + f32::from(label.start) * self.cw;
            let end = r.x + f32::from(label.end) * self.cw;
            self.mask(strip(mask_start, x), true);
            self.mask(strip(x, end), false);
            mask_start = end;
        }
        self.mask(strip(mask_start, right), true);

        let mut line_start = r.x;
        let gap = (self.cw * 0.5).floor();
        // Keep the label in its cells. Narrow the gap near a corner so the
        // stroke can finish the turn without crossing into the text.
        let radius = if outline.joined && !footer {
            0.
        } else {
            outline.radius
        };
        let left_turn = outline.body.x + radius;
        let right_turn = outline.body.x + outline.body.width - radius;
        for (i, label) in labels.iter().enumerate() {
            let x = r.x + f32::from(label.start) * self.cw;
            let end = r.x + f32::from(label.end) * self.cw;
            let rect = strip(x, end);
            let next = labels
                .get(i + 1)
                .map_or(right, |l| r.x + f32::from(l.start) * self.cw);
            let from = (x - gap).max(left_turn.min(x)).max(line_start);
            let to = (end + gap).min(right_turn.max(end)).min(next);
            self.band(outline, strip(line_start, from), true);
            let clip = strip(from, to);
            self.band(outline, clip, false);
            self.output.push(NativePrimitive::Label {
                rect,
                clip,
                background: outline.paper,
                footer,
                overlay: outline.overlay,
                offset_x: 0.,
            });
            line_start = to;
        }
        self.band(outline, strip(line_start, right), true);
    }

    fn edge(
        &self,
        edge: Edge,
        glyph: &str,
        labels: &[Range<u16>],
        thumbs: &mut Vec<Thumb>,
    ) -> Option<()> {
        let w = (self.rect.width / self.cw).round() as u16;
        let h = (self.rect.height / self.ch).round() as u16;
        let vertical = matches!(edge, Edge::Left | Edge::Right);
        let end = if vertical { h } else { w } - 1;
        let at = |i| match edge {
            Edge::Left => self.relative_cell(0, i),
            Edge::Right => self.relative_cell(w - 1, i),
            Edge::Top => self.relative_cell(i, 0),
            Edge::Bottom => self.relative_cell(i, h - 1),
        };
        let mut i = 1;
        while i < end {
            if labels.iter().any(|label| label.contains(&i)) {
                i += 1;
                continue;
            }
            let cell = at(i)?;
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
                let next = at(i)?;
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
            let unit = if vertical { self.ch } else { self.cw };
            thumbs.push(Thumb {
                edge,
                range: from * unit..to * unit,
                color,
            });
        }
        Some(())
    }
}
