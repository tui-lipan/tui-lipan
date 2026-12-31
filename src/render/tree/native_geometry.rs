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
                Frame::new()
                    .border(true)
                    .style(Style::new().fg(Color::Blue))
                    .child(Text::new("Stationary pane")),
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
    fn only_a_visible_flattened_dialog_suppresses_the_native_base_outline() {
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
                let outline = base.primitives.iter().any(|op| {
                    matches!(
                        op,
                        NativePrimitive::Box {
                            stroke: Some(_),
                            ..
                        }
                    )
                });
                assert_eq!(
                    outline,
                    visible < limit,
                    "limit={limit}, visible={visible}, depth={depth:?}, elapsed={elapsed}"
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
