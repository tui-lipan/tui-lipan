//! Map retained elements into the surfaces the host will actually draw. Allocation
//! remains in the same coordinate system as hit testing. Floating-point placement
//! inside the allocation is independent of terminal column boundaries.
use super::{offset::render_offset_for_node, surfaces::clip_bounds};
use crate::{
    app::presentation::OverlaySurfaceKey,
    core::node::{NodeId, NodeKind, NodeTree},
    host::{NativeRect, PixelSize, PresentationFrame},
    style::{Rect, VisualEffect},
};

pub(super) fn cells(rect: Rect, cell: PixelSize) -> NativeRect {
    let (w, h) = (cell.width as f32, cell.height as f32);
    NativeRect::new(
        f32::from(rect.x) * w,
        f32::from(rect.y) * h,
        f32::from(rect.w) * w,
        f32::from(rect.h) * h,
    )
}

/// A promoted viewport is painted into its own buffer, including the rows
/// that slide into view during the gesture. The compositor clips the moving
/// surface to its viewport. Clipping here as well would discard the overscan.
pub(super) fn scroll_content(
    id: NodeId,
    frame: &PresentationFrame<'_>,
) -> Option<(usize, NativeRect)> {
    let (index, surface) = frame
        .surfaces
        .iter()
        .enumerate()
        .skip(1)
        .find(|(_, surface)| {
            surface.native_owner == Some(OverlaySurfaceKey::Scroll(id))
                && surface.native_scroll.is_some()
        })?;
    let buffer = NativeRect::new(
        0.0,
        0.0,
        f32::from(surface.cells.width()) * frame.cell_size.width as f32,
        f32::from(surface.cells.height()) * frame.cell_size.height as f32,
    );
    Some((index, buffer))
}

/// Find the innermost promoted ancestor. Subtract its *layout* origin,
/// not the moving presentation origin. A fractional scroll thus moves the
/// whole layer just once, including its text, overscan and native controls.
pub(super) fn surface_rect(
    tree: &NodeTree,
    id: NodeId,
    frame: &PresentationFrame<'_>,
) -> Option<(usize, NativeRect, NativeRect)> {
    if let Some((index, buffer)) = scroll_content(id, frame) {
        return (!tree.node(id).portal_suppressed).then_some((index, buffer, buffer));
    }
    chrome_rect(tree, id, frame)
}

/// Borders and scrollbars remain on the stationary surface even when the
/// node's viewport scrolls. A scrolling ancestor still moves the whole node.
pub(super) fn chrome_rect(
    tree: &NodeTree,
    id: NodeId,
    frame: &PresentationFrame<'_>,
) -> Option<(usize, NativeRect, NativeRect)> {
    chrome_bounds(tree, id, frame, None)
}

pub(super) fn chrome_bounds(
    tree: &NodeTree,
    id: NodeId,
    frame: &PresentationFrame<'_>,
    layers: Option<&super::native_layers::Layers>,
) -> Option<(usize, NativeRect, NativeRect)> {
    let cell = frame.cell_size;
    let node = tree.node(id);
    if node.portal_suppressed || node.rect.w == 0 || node.rect.h == 0 {
        return None;
    }
    let placed = |n| render_offset_for_node(tree, n).apply_to_rect(tree.node(n).rect);
    let mut rect = placed(id);
    let mut clip = rect;
    let mut index = 0;
    let mut origin = (0, 0);
    for parent in std::iter::successors(Some(id), |&id| tree.node(id).parent) {
        let n = tree.node(parent);
        // A flat control sampled from one cell would erase a spatial
        // effect such as a gradient or shimmer. Keep the affected grid.
        if let NodeKind::EffectScope(scope) = &n.kind
            && !layers.is_some_and(|l| l.supports(parent))
            && scope.effects.iter().any(|effect| {
                !matches!(
                    effect,
                    VisualEffect::ColorTransform { .. }
                        | VisualEffect::Monochrome { .. }
                        | VisualEffect::PaletteQuantize { .. }
                        | VisualEffect::ContrastPolicy(_)
                )
            })
        {
            return None;
        }
        // Geometry stops at the owning surface. Effects above it still
        // apply to a split overlay in the cell painter.
        if index != 0 {
            continue;
        }
        let overlay = tree.overlay_roots().iter().find(|o| o.id == parent);
        let owner = frame
            .surfaces
            .iter()
            .enumerate()
            .skip(1)
            .find(|(_, s)| match s.native_owner {
                Some(OverlaySurfaceKey::Scroll(k)) => k == parent && k != id,
                Some(OverlaySurfaceKey::Node(k) | OverlaySurfaceKey::Pane(k)) => k == parent,
                Some(OverlaySurfaceKey::Managed(k)) => {
                    overlay.is_some_and(|o| o.overlay_id == Some(k))
                }
                _ => false,
            });
        if let Some((i, surface)) = owner {
            index = i;
            let bounds = placed(parent);
            origin = surface.native_scroll.map_or((bounds.x, bounds.y), |plan| {
                (
                    plan.viewport.x.saturating_sub_unsigned(plan.extra_left),
                    plan.viewport.y.saturating_sub_unsigned(plan.extra_top),
                )
            });
            continue;
        }
        // An overlay flattened into the base may hide arbitrary parts of the
        // underlying app. Keep that paint intact.
        if overlay.is_some() {
            return None;
        }
        if parent != id
            && let Some(bounds) = clip_bounds(n)
        {
            clip = clip.intersection(&render_offset_for_node(tree, parent).apply_to_rect(bounds));
        }
    }
    // A fully faded dialog can lack a surface without painting into the base.
    // Keep the underlying controls native until something actually covers them.
    if index == 0
        && !layers.is_some_and(|l| l.flattened())
        && tree.overlay_roots().iter().any(|o| {
            !frame
                .surfaces
                .iter()
                .any(|s| s.native_owner == Some(super::surfaces::overlay_key(o)))
                && !super::surfaces::overlay_is_invisible_noop(tree, o)
        })
    {
        return None;
    }
    let local = |r: &mut Rect| {
        r.x = r.x.saturating_sub(origin.0);
        r.y = r.y.saturating_sub(origin.1);
    };
    local(&mut rect);
    local(&mut clip);
    let s = &frame.surfaces[index];
    let clip = cells(clip, cell).intersection(NativeRect::new(
        0.0,
        0.0,
        f32::from(s.cells.width()) * cell.width as f32,
        f32::from(s.cells.height()) * cell.height as f32,
    ));
    (clip.width > 0.0 && clip.height > 0.0).then_some((index, cells(rect, cell), clip))
}

#[cfg(test)]
mod tests {
    use crate::ClockMode;
    use crate::host::{HostProfile, HostedApp, NativePrimitive, PixelSize, PresentOutcome};
    use crate::prelude::*;
    use std::{cell::Cell, rc::Rc, time::Duration};

    #[derive(Debug)]
    struct Wipe;
    impl crate::CellEffect for Wipe {
        fn apply(&self, _: &mut crate::EffectCell, _: &crate::EffectContext) {}
        fn uses_backdrop(&self) -> bool {
            true
        }
        fn image_mask(&self, ctx: &crate::EffectPrepareContext) -> Option<crate::CellMask> {
            ctx.elapsed.is_zero().then(|| crate::CellMask {
                origin: (0, 0),
                w: 8,
                h: ctx.bounds.h,
                bits: vec![u64::MAX; 2].into(),
            })
        }
        fn prepare(
            &self,
            _: &crate::EffectPrepareContext,
        ) -> Option<Box<dyn crate::PreparedCellEffect>> {
            Some(Box::new(Wipe))
        }
    }

    impl crate::PreparedCellEffect for Wipe {
        fn apply(&self, _: &mut crate::EffectCell, _: &crate::EffectContext) {}
        fn apply_with_backdrop(
            &self,
            cell: &mut crate::EffectCell,
            under: &crate::EffectCell,
            ctx: &crate::EffectContext,
        ) {
            if !ctx.elapsed.is_zero() {
                return;
            }
            if ctx.x >= 8 {
                *cell = under.clone();
            }
            if cell.bg() == crate::TerminalColor::Black {
                cell.set_bg(crate::TerminalColor::Rgb(ctx.x as u8, ctx.y as u8, 90));
            }
            if ctx.x == 7 || (ctx.x == 0 && ctx.y == 0) {
                cell.set_fg(crate::TerminalColor::Rgb(255, 120, 10));
            }
        }
    }

    struct Switch(Option<f32>);
    impl Component for Switch {
        type Properties = ();
        type State = ();
        type Message = ();
        fn create_state(&self, _: &()) {}
        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
            Update::none()
        }
        fn view(&self, _: &Context<Self>) -> Element {
            let pane = |ink| {
                VStack::new()
                    .style(Style::new().bg(Color::Black))
                    .child(
                        HStack::new()
                            .height(Length::Px(1))
                            .style(Style::new().bg(ink).fg(Color::Black))
                            .child(Text::new(" Pane")),
                    )
                    .child(
                        Frame::new()
                            .border(true)
                            .border_style(BorderStyle::Rounded)
                            .detached_heading(true)
                            .centered_border(true)
                            .style(Style::new().fg(ink).bg(Color::Black))
                            .child(Text::new("Content")),
                    )
            };
            let split = HStack::new()
                .child(pane(Color::Green).width(Length::Px(12)))
                .child(pane(Color::Red));
            let incoming: Element = match self.0 {
                Some(opacity) => Animated::new(split).opacity(opacity).into(),
                None => EffectScope::new().custom_effect(Wipe).child(split).into(),
            };
            ZStack::new()
                .child(pane(Color::Blue))
                .child(incoming)
                .into()
        }
    }

    fn switch_profile() -> HostProfile {
        let mut profile = HostProfile::new(
            24,
            8,
            PixelSize {
                width: 10,
                height: 20,
            },
        );
        profile.native_rendering = true;
        profile.max_surfaces = 4;
        profile.clock = ClockMode::Controlled;
        profile
    }

    #[test]
    fn crossfade_keeps_one_rounded_cap_at_each_outer_edge() {
        for opacity in [0.25, 0.75] {
            let mut app =
                HostedApp::new(App::new(), Switch(Some(opacity)), (), switch_profile(), ())
                    .unwrap();
            let frame = app.frame().unwrap().unwrap();
            for x in [5., 235.] {
                let caps = frame.surfaces[0]
                    .primitives
                    .iter()
                    .filter(|op| {
                        matches!(op, NativePrimitive::Box { clip, radius, stroke: None, .. }
                        if *radius > 0. && clip.y == 0. && x >= clip.x && x < clip.x + clip.width)
                    })
                    .count();
                assert_eq!(caps, 1, "x={x}, opacity={opacity}");
            }
        }
    }

    #[test]
    fn wipe_keeps_both_headings_and_lights_only_the_visible_stroke() {
        let mut app = HostedApp::new(App::new(), Switch(None), (), switch_profile(), ()).unwrap();
        let frame = app.frame().unwrap().unwrap();
        let base = &frame.surfaces[0];
        let at = |x, y| {
            base.primitives
                .iter()
                .filter_map(move |op| {
                    let NativePrimitive::Box {
                        rect,
                        clip,
                        fill,
                        stroke,
                        radius,
                        ..
                    } = op
                    else {
                        return None;
                    };
                    (*radius > 0.
                        && x >= clip.x
                        && x < clip.x + clip.width
                        && y >= clip.y
                        && y < clip.y + clip.height)
                        .then_some((rect.width, stroke.map_or(*fill, |s| s.0)))
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(at(5., 10.), [(111., Color::Green)]);
        // A cap has its own colored background and an unused foreground.
        // The parent visible around it and outside the inset stroke needs
        // the wipe at that exact position on either side of the front.
        for (x, y) in [(0, 0), (23, 0), (7, 1), (8, 1), (0, 3), (23, 3), (7, 7)] {
            let pixel = (f32::from(x) * 10. + 1., f32::from(y) * 20. + 1.);
            let background = base.primitives.iter().find_map(|op| match op {
                NativePrimitive::Box {
                    clip,
                    fill,
                    radius: 0.,
                    stroke: None,
                    ..
                } if pixel.0 >= clip.x
                    && pixel.0 < clip.x + clip.width
                    && pixel.1 >= clip.y
                    && pixel.1 < clip.y + clip.height =>
                {
                    Some(*fill)
                }
                _ => None,
            });
            assert_eq!(
                background,
                Some(Color::Rgb(x, y, 90)),
                "background at {x},{y}"
            );
        }
        assert_eq!(at(235., 10.), [(231., Color::Blue)]);
        assert_eq!(at(75., 30.), [(111., Color::Rgb(255, 120, 10))]);
        assert_eq!(at(85., 30.), [(231., Color::Blue)]);
        assert!(
            at(115., 70.).is_empty(),
            "hidden divider painted over the old pane"
        );

        // At the last paint the effect returns no mask, but remains mounted.
        let generation = frame.generation;
        app.presented(generation, PresentOutcome::Presented);
        app.advance_clock(Duration::from_millis(50));
        app.request_redraw();
        let settled = app.frame().unwrap().unwrap();
        assert!(settled.surfaces[0].primitives.iter().any(|op| matches!(op,
            NativePrimitive::Box { rect, stroke: Some((Color::Red, _)), radius, .. }
            if *radius > 0. && rect.x > 120.
        )));
    }

    struct Dialogs(Rc<Cell<usize>>);

    impl Component for Dialogs {
        type Properties = ();
        type State = ();
        type Message = ();
        fn create_state(&self, _: &()) {}
        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
            Update::none()
        }
        fn view(&self, _: &Context<Self>) -> Element {
            let mut root = ZStack::new().child(
                HStack::new()
                    .child(
                        Frame::new()
                            .border(true)
                            .width(Length::Px(24))
                            .style(Style::new().fg(Color::Blue))
                            .child(Text::new("Stationary pane")),
                    )
                    .child(Text::new("Other")),
            );
            for i in 0..self.0.get() {
                let modal: Element = Modal::new()
                    .width(Length::Px(24))
                    .frame_style(Style::new().bg(Color::Blue))
                    .backdrop_style(Style::new().dim_by(0.35))
                    .animation(VisibilityAnimation::new().handoff())
                    .child(Text::new("Picker"))
                    .into();
                root = root.child(modal.key(i.to_string()));
            }
            root.into()
        }
    }

    #[test]
    fn dialog_keeps_the_exposed_outline_even_when_flattened() {
        for limit in [3, 1] {
            let mut profile = HostProfile::new(
                48,
                12,
                PixelSize {
                    width: 12,
                    height: 25,
                },
            );
            profile.clock = ClockMode::Controlled;
            profile.max_surfaces = limit;
            profile.native_rendering = true;
            let depth = Rc::new(Cell::new(0));
            let mut app =
                HostedApp::new(App::new(), Dialogs(depth.clone()), (), profile, ()).unwrap();
            let mut check = |elapsed, visible: usize| {
                app.advance_clock(Duration::from_millis(elapsed));
                app.advance().unwrap();
                // Inspect the first frame even if the host would skip an unchanged scene.
                app.request_redraw();
                let frame = app.frame().unwrap().unwrap();
                assert_eq!(
                    frame.surfaces.len(),
                    limit.min(1 + visible),
                    "limit={limit}, depth={depth:?}, visible={visible}, elapsed={elapsed}"
                );
                let base = &frame.surfaces[0];
                // The right side crosses the middle of the dialog. Only
                // the segment inside a merged dialog belongs to the grid.
                let stroke_at = |y: f32| {
                    base.primitives.iter().any(|op| {
                        matches!(op, NativePrimitive::Box { clip, stroke: Some(_), .. }
                        if clip.x <= 282. && clip.x + clip.width > 282.
                        && clip.y <= y && clip.y + clip.height > y)
                    })
                };
                assert!(stroke_at(12.), "exposed corner disappeared at {elapsed}ms");
                assert_eq!(
                    stroke_at(150.),
                    visible < limit,
                    "limit={limit}, visible={visible}, depth={depth:?}, elapsed={elapsed}, ops={:?}",
                    base.primitives
                );
                let generation = frame.generation;
                app.presented(generation, PresentOutcome::Presented);
            };
            check(0, 0);
            for count in [1, 2] {
                depth.set(count);
                check(0, count - 1);
                for _ in 0..3 {
                    check(50, count);
                }
            }
            for count in [1, 0] {
                depth.set(count);
                check(0, count + 1);
                check(50, count + 1);
                check(50, count);
            }
        }
    }
}
