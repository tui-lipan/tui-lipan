//! Pixel accents follow the bands already allocated and painted by Frame.
//! Check the final cells first. A child, merged seam or scrollbar may have
//! taken over a band, in which case that paint must survive intact.
use super::{Control, colors, overlay::Heading};
use crate::app::presentation::OverlaySurfaceKey;
use crate::core::node::{Node, NodeTree};
use crate::host::{NativePrimitive, NativeRect, PresentationFrame};
use crate::render::common::{from_cell_color, paint_to_cell_bg, to_cell_color};
use crate::render::renderers::frame::render::decoration_band;
use crate::render::tree::{native_geometry::chrome_bounds, surfaces::inherited_surface_bg};
use crate::style::{BorderEdges, Color, Edge, Padding, Rect};
use crate::widgets::internal::{FrameNode, compute_frame_geometry};
use crate::widgets::{DecorationGlyph, DecorationPlacement, EdgeDecoration, HeadingMode};

fn parent_background(tree: &NodeTree, node: &Node, frame: &PresentationFrame<'_>) -> Color {
    node.parent.map_or(Color::Reset, |parent| {
        from_cell_color(inherited_surface_bg(
            tree,
            parent,
            frame.background.map(to_cell_color),
        ))
    })
}

pub(super) fn status_bar(
    paint: &mut Control<'_, '_>,
    tree: &NodeTree,
    node: &Node,
    frame: &PresentationFrame<'_>,
    rounded: bool,
    inset_ends: bool,
) {
    let bar = paint.rect;
    if node.rect.h != 1 || node.rect.w < 2 || bar != paint.clip {
        return;
    }
    let Some(fills) = cap_colors(paint, bar) else {
        return;
    };
    // Match centered frame borders when inset. Keep any curve inside
    // the blank portion of the end cell.
    let inset = if inset_ends {
        (paint.cw - paint.rule_width()) * 0.5
    } else {
        0.
    };
    let radius = if rounded {
        (paint.cw - inset).min(bar.height * 0.5)
    } else {
        0.
    };
    paint.backdrop = parent_background(tree, node, frame);
    bar_corners(paint, bar, bar.inset(inset, 0.), radius, fills, true);
}

pub(super) fn paint(
    paint: &mut Control<'_, '_>,
    tree: &NodeTree,
    node: &Node,
    panel: &FrameNode,
    frame: &PresentationFrame<'_>,
    index: usize,
) -> Option<(u32, u32)> {
    if (!panel.border && panel.decorations.is_empty())
        || panel.compact
        || panel.border_gradient.is_some()
        || !panel.tab_titles.is_empty()
        || (panel.border && panel.border_edges != BorderEdges::All)
        || panel.join_overlap.top
        || panel.join_overlap.left
        || paint.rect != paint.clip
    {
        return None;
    }
    let surface = &frame.surfaces[index];
    let full_surface =
        node.rect.w == surface.cells.width() && node.rect.h == surface.cells.height();
    let outer_overlay = full_surface
        && matches!(
            surface.native_owner,
            Some(OverlaySurfaceKey::Managed(_) | OverlaySurfaceKey::Node(_))
        );
    // Outer borders own the overlay's clip and shadow, so overlay.rs
    // collects those atomically, including their decorations.
    if outer_overlay && panel.border {
        return None;
    }

    let inner = node.rect.inset(panel.decoration_outside_padding());
    if inner.w < 3 || inner.h < 2 || (panel.border && inner.h < 3) {
        return None;
    }
    let radius = if outer_overlay {
        surface.corner_radius
    } else if panel.border {
        // outline() applies this radius only to a resolved Rounded border.
        (paint.cw * 0.75).min(paint.ch * 0.45).round()
    } else {
        // An inline decoration occupies a band. It does not lift the panel.
        0.
    };
    let detached = panel.heading_mode == HeadingMode::Detached;
    let bar = if panel.heading_mode != HeadingMode::Independent
        && panel.border
        && !panel.has_header
        && !panel.header.has_labels()
        && node.rect == inner
    {
        preceding_bar(tree, node, frame, index, paint)
    } else {
        None
    };
    if !outer_overlay {
        // A pane is composited over its terminal fallback. A transparent
        // hole would expose the square cell underneath. Reset resolves to
        // the child application's own background before host effects.
        paint.backdrop = parent_background(tree, node, frame);
    }
    let start = paint.output.len();
    let outer = paint.rect;
    paint.rect = paint.translated(node.rect, inner);
    let body = if panel.border {
        let heading = match bar {
            Some(_) if detached => Heading::Detached,
            Some((_, Some(_))) => Heading::Joined,
            Some((_, None)) => Heading::GlyphCaps,
            None => Heading::None,
        };
        paint.outline(panel, radius, None, heading)
    } else {
        Some((paint.rect, radius, false))
    };
    paint.rect = outer;
    let Some((body, _, half_caps)) = body.filter(|&(body, radius, _)| {
        if let Some((area, Some(fill))) = bar {
            // Keep the entire turn inside the padded cap after insetting the sides.
            let cap = radius.min(paint.cw - (body.x - area.x));
            bar_corners(paint, area, body, cap, [fill; 2], detached);
        }
        decorations(paint, panel, body, radius, start).is_some()
    }) else {
        paint.output.truncate(start);
        return None;
    };
    // A nested frame cannot narrow its parent's shadow. A resizing pane
    // shares its whole chrome box with separately moving edge surfaces.
    if half_caps
        && full_surface
        && node.rect == inner
        && matches!(surface.native_owner, Some(OverlaySurfaceKey::Pane(_)))
        && surface.chrome_box == Some(surface.clip)
    {
        return Some((body.x as u32, (outer.width - body.x - body.width) as u32));
    }
    None
}

/// Only a flush, single-row heading participates. A padded heading can
/// share the outline. Custom caps always keep their own paint.
fn preceding_bar(
    tree: &NodeTree,
    node: &Node,
    frame: &PresentationFrame<'_>,
    index: usize,
    paint: &Control<'_, '_>,
) -> Option<(NativeRect, Option<Color>)> {
    let siblings = &tree.node(node.parent?).children;
    let at = siblings.iter().position(|&id| id == node.id)?;
    let heading = tree.node(*siblings.get(at.checked_sub(1)?)?);
    if heading.rect.h != 1 {
        return None;
    }
    let (owner, area, clip) = chrome_bounds(
        tree,
        heading.id,
        frame,
        paint.source.as_ref().map(|s| s.layers),
    )?;
    if index != owner
        || area != clip
        || area.x != paint.rect.x
        || area.width != paint.rect.width
        || area.y + area.height != paint.rect.y
    {
        return None;
    }
    Some((area, cap_fill(paint, area)))
}

fn cap_fill(paint: &Control<'_, '_>, bar: NativeRect) -> Option<Color> {
    let [a, b] = cap_colors(paint, bar)?;
    (a == b).then_some(a)
}

fn cap_colors(paint: &Control<'_, '_>, bar: NativeRect) -> Option<[Color; 2]> {
    let left = paint.at(bar.x, bar.y)?;
    let right = paint.at(bar.x + bar.width - paint.cw, bar.y)?;
    if left.symbol() != " " || right.symbol() != " " {
        return None;
    }
    let (a, b) = (colors(left).1, colors(right).1);
    (a.to_rgb().is_some() && b.to_rgb().is_some()).then_some([a, b])
}

// Only replace the padded end cells. The center retains all glyphs,
// selection backgrounds, clickable badges and live title updates.
fn bar_corners(
    paint: &mut Control<'_, '_>,
    bar: NativeRect,
    body: NativeRect,
    radius: f32,
    fills: [Color; 2],
    detached: bool,
) {
    let extension = if detached { 0. } else { radius };
    let rect = NativeRect::new(body.x, bar.y, body.width, bar.height + extension);
    for (x, fill) in [bar.x, bar.x + bar.width - paint.cw].into_iter().zip(fills) {
        let clip = NativeRect::new(x, bar.y, paint.cw, bar.height);
        paint.mask(clip, true);
        paint.output.push(NativePrimitive::Box {
            rect,
            clip,
            fill,
            radius,
            stroke: None,
            replace: None,
        });
    }
}

pub(super) fn border_decoration(panel: &FrameNode, edge: Edge) -> Option<&EdgeDecoration> {
    panel
        .decorations
        .iter()
        .rfind(|d| d.edge == edge && d.placement == DecorationPlacement::Border)
}

pub(super) fn decorations(
    paint: &mut Control<'_, '_>,
    panel: &FrameNode,
    mut body: NativeRect,
    radius: f32,
    start: usize,
) -> Option<()> {
    if panel.decorations.is_empty() {
        return Some(());
    }
    let outer = Rect {
        w: (paint.rect.width / paint.cw).round() as u16,
        h: (paint.rect.height / paint.ch).round() as u16,
        ..Rect::default()
    };
    let geometry = compute_frame_geometry(panel, outer, panel.join_overlap, true);
    let mut offsets = Padding::default();
    // A half-block footer extends the panel fill halfway through the
    // reserved bottom row. An adjacent edge ends at that same height.
    let footer = |d: &EdgeDecoration| {
        !panel.border
            && d.placement == DecorationPlacement::Outside
            && d.edge == Edge::Bottom
            && d.glyph == DecorationGlyph::HalfBlock
    };
    let half = panel.decorations.iter().any(footer);
    if half {
        body.height += paint.ch * 0.5;
    }
    if !panel.border && radius > 0. && panel.style.bg.is_some() {
        panel_corners(paint, body, radius, half);
    }
    let outline = start..paint.output.len();
    for decoration in &panel.decorations {
        let mut band = decoration_band(&geometry, decoration, &mut offsets);
        if footer(decoration) {
            // A vertical accent can paint a cap over either end.
            let sides = panel.decoration_outside_padding();
            band = band.inset(Padding {
                left: sides
                    .left
                    .max(u16::from(border_decoration(panel, Edge::Left).is_some())),
                right: sides
                    .right
                    .max(u16::from(border_decoration(panel, Edge::Right).is_some())),
                ..Padding::default()
            });
        }
        if band.is_empty() {
            continue;
        }
        let area = paint.translated(outer, band);
        if panel.has_header
            && panel.border
            && decoration.edge == Edge::Top
            && decoration.placement == DecorationPlacement::Border
        {
            if decoration.half_cell_caps {
                for (x, cap) in [
                    (area.x, decoration.cap_start),
                    (area.x + area.width - paint.cw, decoration.cap_end),
                ] {
                    let glyph = cap.unwrap_or(decoration.glyph).resolve(Edge::Top);
                    if paint.at(x, area.y)?.symbol() != glyph.encode_utf8(&mut [0; 4]) {
                        return None;
                    }
                }
            } else {
                let fill = cap_fill(paint, area)?;
                bar_corners(paint, area, body, radius, [fill; 2], false);
            }
            continue;
        }
        let border = decoration.placement == DecorationPlacement::Border;
        if let Some(ink) = band_ink(paint, panel, decoration, area, band) {
            if !(border && panel.border) {
                band_background(paint, panel, decoration, area, body, radius);
            }
            if footer(decoration) {
                paint.output.push(NativePrimitive::Box {
                    rect: body,
                    clip: area,
                    fill: ink,
                    radius,
                    stroke: None,
                    replace: Some(area),
                });
            } else if border && panel.border && radius > 0. {
                let taper = Taper {
                    edge: decoration.edge,
                    ink,
                    width: accent_width(paint, decoration, area),
                    reach: paint.cw.min(area.width.min(area.height)),
                };
                taper.apply(paint, outline.clone(), body);
            } else {
                accent(paint, decoration, body, area, ink, radius, panel.border);
            }
        } else if border && panel.border {
            // The outline would otherwise hide custom border art.
            return None;
        }
    }
    Some(())
}

// Only restore cells after validating their glyphs. An explicit background
// on a borderless edge would otherwise leave square corners behind the stripe.
fn band_background(
    paint: &mut Control<'_, '_>,
    panel: &FrameNode,
    d: &EdgeDecoration,
    area: NativeRect,
    body: NativeRect,
    radius: f32,
) {
    use DecorationPlacement::{Border, Inside, Outside};
    let Some(cell) = paint.at(area.x, area.y) else {
        return;
    };
    let bg = colors(cell).1;
    let fill = if d.placement == Border && bg.to_rgb().is_some() {
        Some(bg)
    } else if bg == Color::Reset && d.style.bg.is_none() {
        // With no explicit background show the container or panel underneath.
        if d.placement == Outside {
            None
        } else {
            panel
                .inner_style()
                .filter(|_| d.placement == Inside)
                .and_then(|s| s.bg)
                .or(panel.style.bg)
                .and_then(|bg| paint_to_cell_bg(bg, Some(paint.backdrop)))
                .map(from_cell_color)
        }
    } else {
        return;
    };
    paint.mask(area, true);
    if let Some(fill) = fill {
        paint.output.push(NativePrimitive::Box {
            rect: body,
            clip: area,
            fill,
            radius,
            stroke: None,
            replace: None,
        });
    }
}

fn panel_corners(paint: &mut Control<'_, '_>, body: NativeRect, radius: f32, half: bool) {
    // Repaint only empty padding. The remaining panel can contain
    // live images, highlights or text belonging to child widgets.
    for x in [body.x, body.x + body.width - paint.cw] {
        for y in [body.y, body.y + body.height - paint.ch] {
            // The footer covers only half a cell. Its own paint controls
            // the bottom bend without erasing the preceding whole row.
            if half && y != body.y {
                continue;
            }
            let Some(cell) = paint.at(x, y) else {
                continue;
            };
            if cell.symbol() == " " && colors(cell).1.to_rgb().is_some() {
                let corner = NativeRect::new(x, y, paint.cw, paint.ch);
                paint.mask(corner, false);
                paint.output.push(NativePrimitive::Box {
                    rect: body,
                    clip: corner,
                    fill: colors(cell).1,
                    radius,
                    stroke: None,
                    replace: None,
                });
            }
        }
    }
}

fn band_ink(
    paint: &Control<'_, '_>,
    panel: &FrameNode,
    d: &EdgeDecoration,
    area: NativeRect,
    band: Rect,
) -> Option<Color> {
    if d.thickness != 1 || matches!(d.glyph, DecorationGlyph::Custom(_)) {
        return None;
    }
    let vertical = matches!(d.edge, Edge::Left | Edge::Right);
    let glyph = d.glyph.resolve(d.edge);
    if !matches!(
        (vertical, glyph),
        (true, '┃' | '│') | (false, '━' | '─' | '▬' | '▀')
    ) {
        return None;
    }
    let length = if vertical { band.h } else { band.w };
    let mut ink = None;
    for i in 0..length {
        let (x, y) = if vertical {
            (area.x, area.y + f32::from(i) * paint.ch)
        } else {
            (area.x + f32::from(i) * paint.cw, area.y)
        };
        let c = paint.at(x, y)?;

        let cap = if i == 0 {
            d.cap_start
        } else if i + 1 == length {
            d.cap_end
        } else {
            None
        };
        let expected = cap.unwrap_or(d.glyph).resolve(d.edge);
        if matches!(cap, Some(DecorationGlyph::Custom(_))) {
            return None;
        }
        let mut bytes = [0; 4];
        let expected = expected.encode_utf8(&mut bytes);
        if c.symbol() != expected {
            // The cell painter joins a border decoration to its two
            // corners. Accept exactly that junction, preserving other art.
            if !panel.border
                || d.placement != DecorationPlacement::Border
                || (i != 0 && i + 1 != length)
            {
                return None;
            }
            let joined = [Some(panel.border_style), panel.focus_border_style()]
                .into_iter()
                .flatten()
                .any(|style| {
                    let g = style.glyphs();
                    let corner = match (d.edge, i == 0) {
                        (Edge::Top | Edge::Left, true) => g.top_left,
                        (Edge::Right, true) | (Edge::Top, false) => g.top_right,
                        (Edge::Left, false) | (Edge::Bottom, true) => g.bottom_left,
                        (Edge::Right | Edge::Bottom, false) => g.bottom_right,
                    };
                    let mut cell = crate::render::buffer::Cell::new(corner);
                    crate::render::symbols::merge_symbol(
                        &mut cell,
                        expected,
                        panel.border_merge_mode,
                    );
                    cell.symbol() == c.symbol()
                });
            if !joined {
                return None;
            }
        }
        let color = colors(c).0;
        if ink.is_some_and(|v| v != color) {
            return None;
        }
        ink = Some(color);
    }
    ink.filter(|v| v.to_rgb().is_some())
}

fn accent_width(paint: &Control<'_, '_>, d: &EdgeDecoration, area: NativeRect) -> f32 {
    // AutoBlock resolves to a heavy line on vertical edges and a block on
    // horizontal edges. Follow the actual glyph, including at a tapered join.
    let width = match d.glyph.resolve(d.edge) {
        '│' | '─' => paint.rule_width(),
        '┃' | '━' => 2. * paint.rule_width(),
        _ => (paint.cw * 0.5).round().max(1.),
    };
    width.min(area.width.min(area.height))
}

// The wide edge and the adjoining rule share the same outside arc. Vary
// just the inside stroke within the corner cell, preserving existing label
// gaps and the single antialiased boundary of an overlay.
struct Taper {
    edge: Edge,
    ink: Color,
    width: f32,
    reach: f32,
}

impl Taper {
    fn apply(
        &self,
        paint: &mut Control<'_, '_>,
        outline: std::ops::Range<usize>,
        body: NativeRect,
    ) {
        let vertical = matches!(self.edge, Edge::Left | Edge::Right);
        let far = matches!(self.edge, Edge::Right | Edge::Bottom);
        let extent = if vertical { body.width } else { body.height };
        // Distance into the panel, measured from the decorated edge.
        let slice = |from: f32, to: f32| {
            let at = if far { extent - to } else { from };
            if vertical {
                NativeRect::new(body.x + at, body.y, to - from, body.height)
            } else {
                NativeRect::new(body.x, body.y + at, body.width, to - from)
            }
        };
        for index in outline {
            let NativePrimitive::Box {
                rect,
                clip,
                radius,
                stroke: Some((_, thin)),
                fill,
                ..
            } = &mut paint.output[index]
            else {
                continue;
            };
            if *rect != body {
                continue;
            }
            let (radius, thin, fill) = (*radius, *thin, *fill);
            // The join under a separate title bar has square corners.
            let reach = if radius == 0. { self.width } else { self.reach };
            let band = clip.intersection(slice(0., reach));
            if band.width <= 0. || band.height <= 0. {
                continue;
            }

            // Leave the rest of the rule available for another decorated
            // edge. Each pixel gets the original fill and just one stroke.
            *clip = clip.intersection(slice(reach, extent));
            let mut draw = |clip: NativeRect, weight| {
                if clip.width > 0. && clip.height > 0. {
                    paint.output.push(NativePrimitive::Box {
                        rect: body,
                        clip,
                        fill,
                        stroke: Some((self.ink, weight)),
                        radius,
                        replace: None,
                    });
                }
            };
            let straight = if vertical {
                band.y >= body.y + radius && band.y + band.height <= body.y + body.height - radius
            } else {
                band.x >= body.x + radius && band.x + band.width <= body.x + body.width - radius
            };
            if straight || reach <= self.width {
                draw(band, self.width);
                continue;
            }

            draw(band.intersection(slice(0., self.width)), self.width);
            // Sample once per physical pixel, bounding work for huge fonts.
            let span = reach - self.width;
            let steps = (span as u16).min(32);
            let mut from = self.width;
            for i in 1..=steps {
                let to = self.width + (span * f32::from(i) / f32::from(steps)).round();
                let weight = self.weight_at((from + to) * 0.5, radius, thin);
                draw(band.intersection(slice(from, to)), weight);
                from = to;
            }
        }
    }

    fn weight_at(&self, at: f32, radius: f32, thin: f32) -> f32 {
        // The inside is a quarter ellipse tangent to the accent and the
        // adjoining rule. Convert its height into the radial stroke width
        // used by a rounded box. Past the bend the outside edge is flat.
        let t = (self.reach - at) / (self.reach - self.width);
        let dy = (radius - thin) * (1. - t * t).sqrt();
        let dx = (radius - at).max(0.);
        (radius - dx.hypot(dy)).max(thin).min(self.width)
    }
}

fn accent(
    paint: &mut Control<'_, '_>,
    d: &EdgeDecoration,
    body: NativeRect,
    area: NativeRect,
    ink: Color,
    radius: f32,
    bordered: bool,
) {
    let vertical = matches!(d.edge, Edge::Left | Edge::Right);
    let width = accent_width(paint, d, area);
    let on_edge = d.placement == DecorationPlacement::Border;
    let mut axis = if on_edge { body } else { area };
    if vertical && !on_edge && d.cap_end == Some(DecorationGlyph::CapBottom) {
        // The terminal cap occupies the top half of its last cell.
        axis.height -= paint.ch * 0.5;
    }
    let mut stripe = axis;
    // Center on whole pixels like the cell glyph, even for an odd remainder.
    if vertical {
        stripe.x += if !on_edge {
            ((axis.width - width) * 0.5).floor()
        } else if d.edge == Edge::Right {
            axis.width - width
        } else {
            0.
        };
        stripe.width = width;
    } else {
        stripe.y += if !on_edge {
            ((axis.height - width) * 0.5).floor()
        } else if d.edge == Edge::Bottom {
            axis.height - width
        } else {
            0.
        };
        stripe.height = width;
    }
    if on_edge && !bordered {
        // Reveal only the stripe along the panel silhouette.
        let saved = paint.clip;
        paint.clip = paint.clip.intersection(stripe);
        paint.paint(body, ink, None, radius, None);
        paint.clip = saved;
    } else {
        paint.output.push(NativePrimitive::Accent {
            rect: stripe,
            clip: paint.clip,
            fill: ink,
            radius: if radius == 0. { 0. } else { width * 0.5 },
        });
    }
    // A transparent replacement leaves the original cell backgrounds in
    // place for inset accents and outside bands.
    paint.paint(area, Color::Transparent, None, 0., Some(area));
}

#[cfg(test)]
mod tests {
    use crate::automation::SemanticRole;
    use crate::host::{HostProfile, HostedApp, NativePrimitive, PixelSize};
    use crate::prelude::*;
    use crate::widgets::{DecorationGlyph, DecorationPlacement, EdgeDecoration, HeadingMode};

    const INK: Color = Color::Rgb(241, 53, 120);
    const BASE: Color = Color::Rgb(5, 6, 12);
    const PANEL: Color = Color::Rgb(19, 20, 32);

    struct Pane {
        border: bool,
        style: BorderStyle,
        placement: DecorationPlacement,
        glyph: DecorationGlyph,
        detached: bool,
        footer: bool,
    }

    impl Component for Pane {
        type Properties = ();
        type State = ();
        type Message = ();
        fn create_state(&self, _: &()) {}
        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
            Update::none()
        }
        fn view(&self, _: &Context<Self>) -> Element {
            let bar: Element = HStack::new()
                .padding((0, 1))
                .height(Length::Px(1))
                .style(Style::new().bg(INK))
                .child(Text::new("Build"))
                .into();
            let body = Frame::new()
                .border(self.border)
                .detached_heading(self.detached)
                .border_style(self.style)
                .padding(1)
                .style(Style::new().fg(Color::White).bg(PANEL))
                .decoration(
                    EdgeDecoration::new(Edge::Left)
                        .placement(self.placement)
                        .glyph(self.glyph)
                        .style(Style::new().fg(INK)),
                )
                .child(VStack::new().padding((0, 1)).child(Text::new("log")));
            let body = if self.border && self.footer {
                body.footer_left("Ready")
            } else {
                body
            };
            VStack::new()
                .style(Style::new().bg(BASE))
                .child(bar.semantic_role(SemanticRole::Heading))
                .child(body)
                .into()
        }
    }

    #[test]
    fn detached_heading_keeps_the_same_cells_and_rounds_both_facing_edges() {
        let mut profile = HostProfile::new(
            26,
            9,
            PixelSize {
                width: 10,
                height: 20,
            },
        );
        profile.native_rendering = true;
        let cells = [false, true].map(|detached| {
            let pane = Pane {
                border: true,
                style: BorderStyle::Rounded,
                placement: DecorationPlacement::Inside,
                glyph: DecorationGlyph::AutoHeavy,
                detached,
                footer: false,
            };
            let mut app = HostedApp::new(App::new(), pane, (), profile, ()).unwrap();
            let frame = app.frame().unwrap().unwrap();
            let surface = &frame.surfaces[0];
            let (height, top, radius) = if detached {
                (20., 24., 8.)
            } else {
                (28., 20., 0.)
            };
            assert!(surface.primitives.iter().any(|op| matches!(op,
                NativePrimitive::Box { rect, fill: INK, radius: 8., .. }
                if rect.y == 0. && rect.height == height
            )));
            assert!(surface.primitives.iter().any(|op| matches!(op,
                NativePrimitive::Box { rect, clip, radius: r, stroke: Some(_), .. }
                if rect.y == top && clip.y == 20. && *r == radius
                    && rect.y + rect.height == if detached { 176. } else { 180. }
            )));
            (0..9)
                .map(|y| {
                    (0..26)
                        .map(|x| surface.cells.cell(x, y).unwrap().symbol())
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
        });
        assert_eq!(cells[0], cells[1]);
    }

    #[test]
    fn centered_borders_leave_space_between_tiles_and_align_headings_and_thumbs() {
        struct Tiles;
        impl Component for Tiles {
            type Properties = ();
            type State = ();
            type Message = ();
            fn create_state(&self, _: &()) {}
            fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
                Update::none()
            }
            fn view(&self, _: &Context<Self>) -> Element {
                let bar: Element = HStack::new()
                    .padding((0, 1))
                    .height(Length::Px(1))
                    .style(Style::new().bg(INK))
                    .child(Text::new("Build"))
                    .into();
                let tile = |mode| {
                    Frame::new()
                        .height(Length::Px(5))
                        .heading_mode(mode)
                        .centered_border(true)
                        .border_style(BorderStyle::Rounded)
                        .style(Style::new().fg(Color::White).bg(PANEL))
                        .child(
                            List::new()
                                .border(false)
                                .scrollbar(true)
                                .scrollbar_config(
                                    ScrollbarConfig::new()
                                        .variant(ScrollbarVariant::Integrated)
                                        .thumb('▐')
                                        .thumb_style(Style::new().fg(Color::Cyan)),
                                )
                                .items((0..10).map(|i| ListItem::new(format!("Entry {i}")))),
                        )
                };
                VStack::new()
                    .style(Style::new().bg(BASE))
                    .child(bar)
                    .child(tile(HeadingMode::Joined))
                    .child(tile(HeadingMode::Independent))
                    .into()
            }
        }
        let mut profile = HostProfile::new(
            12,
            11,
            PixelSize {
                width: 10,
                height: 20,
            },
        );
        profile.native_rendering = true;
        let mut app = HostedApp::new(App::new(), Tiles, (), profile, ()).unwrap();
        let frame = app.frame().unwrap().unwrap();
        let surface = &frame.surfaces[0];
        let ops = surface.primitives;
        // The first top edge meets the bar. The facing strokes of the
        // two frames are a cell height apart, centered on rows 5 and 6.
        for (top, bottom) in [(20., 110.5), (129.5, 210.5)] {
            assert!(ops.iter().any(|op| matches!(op,
                NativePrimitive::Box { rect, stroke: Some((_, 1.)), .. }
                if rect.x == 4.5 && rect.width == 111.
                    && rect.y == top && rect.y + rect.height == bottom
            )));
        }
        for x in [0., 110.] {
            assert!(ops.iter().any(|op| matches!(op,
                NativePrimitive::Box { rect, clip, fill: INK, .. }
                if rect.x == 4.5 && rect.width == 111. && rect.height > 20.
                    && clip.x == x && clip.width == 10. && clip.height == 20.
            )));
        }
        assert_eq!(surface.cells.cell(11, 2).unwrap().symbol(), "▐");
        assert!(ops.iter().any(|op| matches!(op,
            NativePrimitive::Accent { rect, .. }
            if rect.x + rect.width * 0.5 == 115. && rect.y == 40.
        )));
    }

    #[test]
    fn integrated_header_keeps_its_caps_and_native_side_strokes() {
        use crate::widgets::DecorationGlyph::Custom;
        use BorderStyle::{Double, Plain, Rounded, Thick};
        struct Header {
            half: bool,
            modal: bool,
            centered: bool,
            style: BorderStyle,
        }
        impl Component for Header {
            type Properties = ();
            type State = ();
            type Message = ();
            fn create_state(&self, _: &()) {}
            fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
                Update::none()
            }
            fn view(&self, _: &Context<Self>) -> Element {
                let mut frame = Frame::new()
                    .centered_border(self.centered)
                    .border_style(self.style)
                    .style(Style::new().fg(Color::White).bg(PANEL))
                    .title_content(
                        Text::new(if self.half { "Build" } else { "<Build>" })
                            .style(Style::new().bg(INK)),
                    );
                if self.half {
                    frame = frame.decoration(
                        EdgeDecoration::new(Edge::Top)
                            .glyph(Custom(' '))
                            .cap_start(Custom('<'))
                            .cap_end(Custom('>'))
                            .half_cell_caps(true)
                            .style(Style::new().fg(INK).bg(PANEL)),
                    );
                }
                let frame = if self.style == Double {
                    frame.child(
                        List::new()
                            .border(false)
                            .scrollbar(true)
                            .scrollbar_config(
                                ScrollbarConfig::new()
                                    .variant(ScrollbarVariant::Integrated)
                                    .thumb('▐')
                                    .thumb_style(Style::new().fg(Color::Cyan)),
                            )
                            .items((0..10).map(|i| ListItem::new(format!("log {i}")))),
                    )
                } else {
                    frame.child(Text::new("log"))
                };
                if self.modal {
                    Modal::new()
                        .chrome(crate::style::OverlayChrome::soft())
                        .border(false)
                        .padding(0)
                        .width(Length::Px(9))
                        .height(Length::Px(5))
                        .child(frame)
                        .into()
                } else {
                    frame.into()
                }
            }
        }
        for (half, modal, centered, style, width, height) in [
            (false, false, false, Rounded, 10, 20),
            (true, true, false, Rounded, 10, 20),
            (true, false, true, Rounded, 10, 20),
            (true, false, false, Rounded, 10, 20),
            (true, false, false, Plain, 10, 20),
            (true, false, false, Thick, 10, 20),
            (true, false, false, Double, 10, 20),
            (true, false, false, Double, 9, 4),
            (true, false, false, Double, 5, 20),
        ] {
            let mut profile = HostProfile::new(9, 5, PixelSize { width, height });
            profile.native_rendering = true;
            profile.max_surfaces = 4;
            let mut app = HostedApp::new(
                App::new(),
                Header {
                    half,
                    modal,
                    centered,
                    style,
                },
                (),
                profile,
                (),
            )
            .unwrap();
            let frame = app.frame().unwrap().unwrap();
            let surface = &frame.surfaces[usize::from(modal)];
            let (left, right, cap) = if half {
                (0, 8, ("<", ">"))
            } else {
                (1, 7, ("<", ">"))
            };
            assert_eq!(
                (
                    surface.cells.cell(left, 0).unwrap().symbol(),
                    surface.cells.cell(right, 0).unwrap().symbol()
                ),
                cap
            );
            let cw = width as f32;
            for x in [left, right] {
                let x = f32::from(x) * cw;
                assert!(!surface.primitives.iter().any(|op| matches!(op,
                    NativePrimitive::Mask { rect, .. } if rect.y == 0. && rect.x < x+cw && rect.x+rect.width > x
                )));
            }
            if modal {
                assert!(
                    !surface.primitives.iter().any(|op| matches!(op,
                        NativePrimitive::Contour { rect, .. } if rect.y > 0.
                    )),
                    "the overlay clip must include the full live title"
                );
                continue;
            }
            if !half {
                assert!(surface.primitives.iter().any(|op| matches!(op,
                    NativePrimitive::Box { rect, clip, stroke: Some((Color::White, 1.)), .. }
                    if rect.y == 10. && clip.x == 0. && clip.y == 20.
                )));
                continue;
            }
            let ch = height as f32;
            let ops = surface.primitives;
            assert!(
                !ops.iter().any(|op| matches!(op,
                    NativePrimitive::Box { clip, stroke: Some(_), .. } if clip.y < ch
                )),
                "rails must not protrude beside the half-block caps"
            );
            let (left, right) = match width {
                5 => (2., 43.), // Leave room for both strokes inside each cell.
                9 => (5., 77.), // Both block glyphs split after pixel five.
                _ => (5., 85.),
            };
            let weight = if style == Thick { 2. } else { 1. };
            let offsets: &[f32] = if style == Double { &[0., 2.] } else { &[0.] };
            for &offset in offsets {
                for x in [left + offset, right - offset - weight] {
                    assert!(ops.iter().any(|op| matches!(op,
                        NativePrimitive::Box { rect, clip, radius, stroke: Some((Color::White, w)), .. }
                        if rect.x == left + offset && rect.x + rect.width == right - offset && *w == weight
                            && clip.y == ch && clip.x <= x && clip.x + clip.width >= x + weight
                            && rect.y + radius.max(weight) <= ch
                    )), "{style:?} rail at {x} must meet the {width}×{height} header");
                }
            }
            if style == Rounded {
                let bottom = if centered { 90.5 } else { 100. };
                assert!(
                    ops.iter().any(|op| matches!(op,
                        NativePrimitive::Box { rect, clip, radius: 8., stroke: Some(_), .. }
                        if rect.y+rect.height == bottom && clip.y == 80.
                    )),
                    "the bottom corners stay rounded"
                );
            }
            if style == Double {
                let thumb_width = if width == 5 { 3. } else { 7. };
                assert!(
                    ops.iter().any(|op| matches!(op,
                        NativePrimitive::Accent { rect, .. }
                        if rect.x + rect.width * 0.5 == right - 1.5 && rect.width == thumb_width
                    )),
                    "the thumb spans both rails"
                );
            }
        }
    }

    #[test]
    fn only_a_flush_heading_gets_a_solid_seam_on_a_dashed_frame() {
        struct Seam(Option<&'static str>, bool, Option<HeadingMode>);
        impl Component for Seam {
            type Properties = ();
            type State = ();
            type Message = ();
            fn create_state(&self, _: &()) {}
            fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
                Update::none()
            }
            fn view(&self, _: &Context<Self>) -> Element {
                let mut root = VStack::new();
                if let Some(title) = self.0 {
                    let bar: Element = HStack::new()
                        .height(Length::Px(1))
                        .style(Style::new().bg(INK))
                        .child(Text::new(title))
                        .into();
                    root = root.child(bar.semantic_role(SemanticRole::Heading));
                }
                let mut frame = Frame::new()
                    .border_style(BorderStyle::HeavyTripleDashed)
                    .style(Style::new().fg(Color::White))
                    .centered_border(self.1);
                if let Some(mode) = self.2 {
                    frame = frame.heading_mode(mode);
                }
                root.child(frame.child(Text::new("log"))).into()
            }
        }
        let mut profile = HostProfile::new(
            10,
            6,
            PixelSize {
                width: 10,
                height: 21,
            },
        );
        profile.native_rendering = true;
        let padded = Some(" Build    ");
        let capped = Some("<Build   >");
        for (pane, joined) in [
            // A semantic heading alone never joins the frame.
            (Seam(padded, false, None), false),
            (Seam(padded, true, Some(HeadingMode::Joined)), true),
            (Seam(capped, false, Some(HeadingMode::Joined)), true),
            (Seam(capped, true, Some(HeadingMode::Joined)), false),
            (Seam(padded, false, Some(HeadingMode::Detached)), false),
            (Seam(None, false, Some(HeadingMode::Joined)), false),
        ] {
            let mut app = HostedApp::new(App::new(), pane, (), profile, ()).unwrap();
            let frame = app.frame().unwrap().unwrap();
            let mut top = 0;
            let mut bottom = 0;
            for op in frame.surfaces[0].primitives {
                if let NativePrimitive::Box {
                    rect,
                    clip,
                    stroke: Some(_),
                    ..
                } = op
                    && clip.width > 2.
                {
                    if clip.y == rect.y {
                        top += 1;
                        if joined {
                            assert_eq!(clip.width, rect.width);
                        }
                    } else {
                        bottom += 1;
                    }
                }
            }
            assert!(top > 0 && bottom > 1);
            assert_eq!(top == 1, joined);
        }
    }

    #[test]
    fn dashed_rails_meet_the_header_and_keep_their_spacing_across_label_gaps() {
        use BorderStyle::*;
        use DecorationGlyph::Custom;
        struct Dashed(BorderStyle, bool);
        impl Component for Dashed {
            type Properties = ();
            type State = ();
            type Message = ();
            fn create_state(&self, _: &()) {}
            fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
                Update::none()
            }
            fn view(&self, _: &Context<Self>) -> Element {
                let mut bar = EdgeDecoration::new(Edge::Top)
                    .glyph(Custom(' '))
                    .style(Style::new().fg(INK).bg(INK));
                if self.1 {
                    bar = bar
                        .cap_start(Custom('▐'))
                        .cap_end(Custom('▌'))
                        .half_cell_caps(true)
                        .style(Style::new().fg(INK).bg(PANEL));
                }
                Frame::new()
                    .centered_border(true)
                    .border_style(self.0)
                    .focus_border_style(if self.1 { Plain } else { Thick })
                    .style(Style::new().fg(Color::White).bg(PANEL))
                    .title_content(Text::new("Build").style(Style::new().bg(INK)))
                    .decoration(bar)
                    .footer_center("Test")
                    .child(
                        List::new()
                            .border(false)
                            .focusable(false)
                            .scrollbar(true)
                            .scrollbar_config(
                                ScrollbarConfig::new()
                                    .variant(ScrollbarVariant::Integrated)
                                    .thumb('▐')
                                    .thumb_style(Style::new().fg(Color::Cyan)),
                            )
                            .items((0..40).map(|i| ListItem::new(format!("log {i}")))),
                    )
                    .into()
            }
        }
        for (styles, weight, width) in [
            (
                [LightDoubleDashed, LightTripleDashed, LightQuadrupleDashed],
                1.,
                10,
            ),
            (
                [HeavyDoubleDashed, HeavyTripleDashed, HeavyQuadrupleDashed],
                2.,
                11,
            ),
        ] {
            let mut profile = HostProfile::new(31, 11, PixelSize { width, height: 21 });
            profile.native_rendering = true;
            let mut previous = (0, 0);
            for style in styles {
                let mut app =
                    HostedApp::new(App::new(), Dashed(style, weight == 1.), (), profile, ())
                        .unwrap();
                let frame = app.frame().unwrap().unwrap();
                let pane = &frame.surfaces[0];
                assert_eq!(pane.cells.cell(0, 2).unwrap().symbol(), style.glyphs().left);
                let ops = pane.primitives;
                assert!(
                    ops.iter().any(|op| matches!(
                        op,
                        NativePrimitive::Accent {
                            fill: Color::Cyan,
                            ..
                        }
                    )),
                    "{style:?} thumb"
                );
                let label = ops
                    .iter()
                    .find_map(|op| match op {
                        NativePrimitive::Label {
                            rect,
                            clip,
                            footer: true,
                            ..
                        } => {
                            assert_eq!(rect, clip);
                            Some(*rect)
                        }
                        _ => None,
                    })
                    .unwrap();
                let mut rows = Vec::new();
                let mut columns = Vec::new();
                for op in ops {
                    if let NativePrimitive::Box {
                        clip,
                        stroke: Some((_, w)),
                        ..
                    } = op
                    {
                        assert_eq!(*w, weight);
                        let overlap = clip.intersection(label);
                        assert_eq!(overlap.width * overlap.height, 0.);
                        if clip.x < width as f32 && clip.y < 210. {
                            rows.push(clip.y);
                        }
                        if clip.y >= 210. && clip.x >= width as f32 && clip.width > weight {
                            columns.push(clip.x);
                        }
                    }
                }
                assert_eq!(rows[0], 21.);
                assert!(rows.len() > previous.0 && columns.len() > previous.1);
                previous = (rows.len(), columns.len());
                let step = rows[1] - rows[0];
                for pair in columns.windows(2) {
                    // A dash that resumes at the label clip can be partial.
                    if pair[1] < label.x || pair[0] > label.x + label.width {
                        assert!(
                            (pair[1] - pair[0] - step).abs() <= 1.,
                            "{style:?}: {pair:?} vs {step}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn only_a_full_promoted_frame_insets_its_shadow_to_the_half_caps() {
        use crate::widgets::DecorationGlyph::Custom;
        struct Float {
            padding: u16,
            resize: f32,
            half: bool,
        }
        impl Component for Float {
            type Properties = ();
            type State = ();
            type Message = ();
            fn create_state(&self, _: &()) {}
            fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
                Update::none()
            }
            fn view(&self, _: &Context<Self>) -> Element {
                let frame = Frame::new()
                    .border_style(BorderStyle::Double)
                    .style(Style::new().fg(Color::White).bg(PANEL))
                    .title_content(Text::new("Build").style(Style::new().bg(INK)))
                    .decoration(
                        EdgeDecoration::new(Edge::Top)
                            .glyph(Custom(' '))
                            .cap_start(Custom('▐'))
                            .cap_end(Custom('▌'))
                            .half_cell_caps(self.half)
                            .style(Style::new().fg(INK).bg(PANEL)),
                    )
                    .child(Text::new("log"));
                Animated::new(VStack::new().padding((0, self.padding)).child(frame))
                    .promote_surface(true)
                    .surface_chrome(Some(crate::style::OverlayChrome::soft()))
                    .surface_size_delta(self.resize, 0.)
                    .into()
            }
        }
        let mut profile = HostProfile::new(
            12,
            5,
            PixelSize {
                width: 11,
                height: 25,
            },
        );
        profile.native_rendering = true;
        profile.max_surfaces = 4;
        for (padding, resize, half) in [
            (0, 0., true),
            (0, 0., false),
            (1, 0., true),
            (0, -0.5, true),
        ] {
            let mut app = HostedApp::new(
                App::new(),
                Float {
                    padding,
                    resize,
                    half,
                },
                (),
                profile,
                (),
            )
            .unwrap();
            let frame = app.frame().unwrap().unwrap();
            let pane = &frame.surfaces[1];
            let chrome = pane.chrome_box.unwrap();
            assert!(pane.shadow.is_some());
            if half && padding == 0 && resize == 0. {
                assert_eq!((chrome.x, chrome.width, chrome.height), (6, 121, 125));
                assert_eq!(pane.corner_radius, 0.);
                assert_eq!(pane.clip.width, 132);
                assert_eq!(pane.cells.cell(0, 0).unwrap().symbol(), "▐");
            } else {
                assert_eq!(chrome.x, 0);
                assert!(pane.corner_radius > 0.);
                if resize != 0. {
                    assert_eq!(chrome.width, 127);
                    assert_eq!(frame.surfaces[2].chrome_box, Some(chrome));
                }
            }
        }
    }

    #[test]
    fn outside_accent_ends_with_the_square_half_row_and_preserves_terminal_caps() {
        struct Dock;
        impl Component for Dock {
            type Properties = ();
            type State = ();
            type Message = ();
            fn create_state(&self, _: &()) {}
            fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
                Update::none()
            }
            fn view(&self, _: &Context<Self>) -> Element {
                Frame::new()
                    .border(false)
                    .style(Style::new().bg(PANEL))
                    .decorations(vec![
                        EdgeDecoration::new(Edge::Bottom)
                            .glyph(DecorationGlyph::HalfBlock)
                            .style(Style::new().fg(PANEL).bg(BASE))
                            .placement(DecorationPlacement::Outside),
                        EdgeDecoration::new(Edge::Left)
                            .glyph(DecorationGlyph::AutoBlock)
                            .style(Style::new().fg(INK).bg(BASE))
                            .placement(DecorationPlacement::Outside)
                            .cap_end(DecorationGlyph::CapBottom),
                    ])
                    .child(Text::new(""))
                    .into()
            }
        }
        let mut profile = HostProfile::new(
            20,
            5,
            PixelSize {
                width: 10,
                height: 21,
            },
        );
        profile.native_rendering = true;
        let mut app = HostedApp::new(App::new(), Dock, (), profile, ()).unwrap();
        let frame = app.frame().unwrap().unwrap();
        let surface = &frame.surfaces[0];
        assert_eq!(surface.cells.cell(0, 4).unwrap().symbol(), "╹");
        assert_eq!(surface.cells.cell(1, 4).unwrap().symbol(), "▀");
        let ops = surface.primitives;
        assert_eq!(surface.cells.cell(0, 1).unwrap().symbol(), "┃");
        assert!(
            ops.iter().any(|op| matches!(op,
                NativePrimitive::Accent { rect, fill: INK, radius: 0., .. }
                    if rect.x == 4. && rect.width == 2. && rect.height == 94.5
            )),
            "the heavy line leaves four pixels clear on either side"
        );
        assert!(ops.iter().any(|op| matches!(op, NativePrimitive::Box { rect,clip,fill:PANEL,radius:0.,.. } if rect.x==10. && rect.height==94.5 && clip.y==84.)));
        assert!(
            !ops.iter().any(
                |op| matches!(op, NativePrimitive::Mask {rect, ..} if rect.x >= 10. && rect.y == 0.)
            ),
            "the square top corners keep their painted cells"
        );
    }

    #[test]
    fn narrow_accents_replace_the_whole_thick_or_double_border() {
        let mut profile = HostProfile::new(
            26,
            9,
            PixelSize {
                width: 10,
                height: 20,
            },
        );
        profile.native_rendering = true;
        for (style, glyph, width) in [
            (BorderStyle::Thick, DecorationGlyph::AutoThin, 1.),
            (BorderStyle::Double, DecorationGlyph::AutoHeavy, 2.),
        ] {
            let pane = Pane {
                border: true,
                style,
                placement: DecorationPlacement::Border,
                glyph,
                detached: false,
                footer: false,
            };
            let mut app = HostedApp::new(App::new(), pane, (), profile, ()).unwrap();
            let frame = app.frame().unwrap().unwrap();
            let ops = frame.surfaces[0].primitives;
            assert!(ops.iter().any(|op| matches!(op,
                NativePrimitive::Accent { rect,fill:INK,.. } if rect.x == 0. && rect.width == width
            )));
            for op in ops {
                if let NativePrimitive::Box {
                    rect,
                    clip,
                    stroke: Some((Color::White, weight)),
                    ..
                } = op
                {
                    let left = crate::host::NativeRect::new(rect.x, rect.y, *weight, rect.height);
                    let visible = left.intersection(*clip);
                    assert!(
                        visible.width == 0. || visible.height == 0.,
                        "{style:?} left a second stripe alongside the accent"
                    );
                }
            }
        }
    }

    #[test]
    fn native_pane_uses_the_terminal_decoration_band_and_keeps_heading_glyphs() {
        use DecorationPlacement::{Border, Inside, Outside};
        let mut profile = HostProfile::new(
            26,
            9,
            PixelSize {
                width: 10,
                height: 20,
            },
        );
        profile.native_rendering = true;
        for (border, style) in [
            (false, BorderStyle::Plain),
            (true, BorderStyle::Rounded),
            (true, BorderStyle::Plain),
        ] {
            for placement in [Border, Inside, Outside] {
                let mut app = HostedApp::new(
                    App::new(),
                    Pane {
                        border,
                        style,
                        placement,
                        glyph: DecorationGlyph::AutoHeavy,
                        detached: false,
                        footer: true,
                    },
                    (),
                    profile,
                    (),
                )
                .unwrap();
                let frame = app.frame().unwrap().unwrap();
                let surface = &frame.surfaces[0];
                assert_eq!(surface.cells.cell(1, 0).unwrap().symbol(), "B");
                let col = match placement {
                    Inside => 1 + u16::from(border),
                    _ => 0,
                };
                assert_eq!(surface.cells.cell(col, 3).unwrap().symbol(), "┃");
                let area = crate::host::NativeRect::new(f32::from(col) * 10., 60., 10., 20.);
                let exposed = if placement == Outside { BASE } else { PANEL };
                assert!(surface.primitives.iter().any(|op| matches!(op,NativePrimitive::Box{rect,clip,fill,..} if *fill==exposed && rect.intersection(*clip).intersection(area)==area)), "missing {placement:?} background with border={border}");
                let stripe = surface
                    .primitives
                    .iter()
                    .find_map(|op| match op {
                        NativePrimitive::Accent {
                            rect, fill: INK, ..
                        } => Some(*rect),
                        NativePrimitive::Box {
                            rect,
                            clip,
                            stroke: Some((INK, _)),
                            ..
                        } => Some(rect.intersection(*clip)),
                        NativePrimitive::Box {
                            rect,
                            fill: INK,
                            clip,
                            ..
                        } if clip.y >= 20. => Some(rect.intersection(*clip)),
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("missing {placement:?} accent with border={border}"));
                assert!(
                    stripe.x >= f32::from(col) * 10.
                        && stripe.x + stripe.width <= f32::from(col + 1) * 10.
                );
                if !border || placement != Border {
                    assert_eq!(stripe.width, 2., "heavy rule in {placement:?}");
                }
                if style == BorderStyle::Plain {
                    assert!(surface.primitives.iter().all(|op| !matches!(op,
                        NativePrimitive::Box { radius, .. } | NativePrimitive::Accent { radius, .. }
                        if *radius > 0.
                    )), "unexpected curve on {placement:?} with border={border}");
                }
                if border {
                    let ops = surface.primitives;
                    let index = ops
                        .iter()
                        .position(|op| {
                            matches!(
                                op,
                                NativePrimitive::Label {
                                    footer: true,
                                    offset_x: 0.,
                                    ..
                                }
                            )
                        })
                        .expect("footer keeps its original column");
                    let NativePrimitive::Label {
                        rect, clip: gap, ..
                    } = ops[index]
                    else {
                        unreachable!()
                    };
                    assert_eq!(gap, rect);
                    for later in &ops[index + 1..] {
                        if let NativePrimitive::Box {
                            rect,
                            clip,
                            fill: BASE,
                            ..
                        } = later
                        {
                            let overlap = rect.intersection(*clip).intersection(gap);
                            assert!(
                                overlap.width == 0. || overlap.height == 0.,
                                "the parent fill must not cover the footer"
                            );
                        }
                    }
                }
                if border && placement == Border {
                    if style == BorderStyle::Plain {
                        // The footer brings the lower edge up half a row.
                        // A square accent reaches both ends of that edge.
                        assert!(surface.primitives.iter().any(|op| matches!(op,
                            NativePrimitive::Box { rect, stroke: Some(_), .. }
                                if rect.y == stripe.y && rect.height == stripe.height
                        )));
                        continue;
                    }
                    // Follow one stroke from the flush heading through the
                    // bottom bend to the thin footer line, with no overdraw.
                    let stroke_at = |x: f32, y: f32| {
                        let mut strokes = surface.primitives.iter().filter_map(|op| {
                            let NativePrimitive::Box {
                                rect,
                                clip,
                                stroke: Some(stroke),
                                ..
                            } = op
                            else {
                                return None;
                            };
                            let area = rect.intersection(*clip);
                            (x >= area.x
                                && x < area.x + area.width
                                && y >= area.y
                                && y < area.y + area.height)
                                .then_some(*stroke)
                        });
                        let stroke = strokes.next().expect("unbroken border");
                        assert!(strokes.next().is_none(), "overlapping corner strokes");
                        stroke
                    };
                    assert_eq!(stroke_at(0.5, 20.5), (INK, 2.));
                    assert_eq!(stroke_at(0.5, 161.5), (INK, 2.));
                    let (ink, bend) = stroke_at(6.5, 169.5);
                    assert_eq!(ink, INK);
                    assert!((1.0..2.0).contains(&bend));
                    assert!(stroke_at(7.5, 169.5).1 < bend);
                    // The line resumes immediately after the last cell of "Ready".
                    assert_eq!(stroke_at(60.5, 169.5), (Color::White, 1.));
                    assert!(surface.primitives.iter().any(|op|matches!(op,NativePrimitive::Box{rect,radius,fill:INK,..} if rect.y==0. && rect.width==260. && *radius>0.)));
                    assert!(surface.primitives.iter().any(|op|matches!(op,NativePrimitive::Box{rect,radius,stroke:Some(_),..} if rect.y==20. && rect.width==260. && *radius==0.)));
                }
            }
        }
    }
}
