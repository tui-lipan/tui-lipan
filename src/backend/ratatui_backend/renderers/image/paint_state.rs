//! Explicit per-frame image paint state carried through a render pass.
//!
//! Replaces the thread-local occlusion, backdrop, pending-effect, and capture-recording
//! guards so every paint pass owns its own state and nested renders cannot interfere.

#[cfg(feature = "terminal-images")]
use std::borrow::Cow;
#[cfg(feature = "terminal-images")]
use std::rc::Rc;
#[cfg(feature = "terminal-images")]
use std::sync::Arc;

use crate::backend::ratatui_backend::image_target::ImageTarget;
#[cfg(feature = "terminal-images")]
use crate::backend::ratatui_backend::image_target::TerminalTarget;
use crate::backend::ratatui_backend::renderers::image_effects::{
    PendingImageEffect, PendingImageLayer,
};
use crate::core::node::NodeId;
use crate::host::PixelSize;
use crate::style::Rect;
use crate::widgets::ImageProtocol;

use super::host_scene::{HostImage, Recolor, SceneRecorder};
#[cfg(feature = "terminal-images")]
use super::native_patches::{NativeRegion, TerminalGraphicsPlan};
use super::{BackdropMask, BackdropMaskLayer, ImageBackdrop, MAX_BACKDROP_LAYERS};
#[cfg(feature = "terminal-images")]
use super::{CaptureImageDraw, CommittedPlans, DesiredScene, uncovered_x_spans};

/// Image-related state accumulated and scoped while painting a single frame.
#[derive(Default)]
pub(crate) struct ImagePaintState {
    backdrops: Vec<ImageBackdrop>,
    pending_effects: Vec<PendingImageEffect>,
    pending_occlusions: Vec<(NodeId, crate::render::layout::Rect)>,
    layer_draws_images: bool,
    #[cfg(feature = "terminal-images")]
    occlusions: Vec<crate::render::layout::Rect>,
    #[cfg(feature = "terminal-images")]
    painted_occlusions: Vec<crate::render::layout::Rect>,
    #[cfg(feature = "terminal-images")]
    uncertain_layers: Vec<crate::render::layout::Rect>,
    #[cfg(feature = "terminal-images")]
    placeholders_painted: bool,
    #[cfg(feature = "terminal-images")]
    capture_images: Option<Vec<CaptureImageDraw>>,
    /// The images of a paint for a host that draws them.
    host: Option<SceneRecorder>,
    /// The native graphics scene of a paint for a terminal.
    #[cfg(feature = "terminal-images")]
    native: NativePaint,
}

/// Native graphics while they are painted. See [`TerminalTarget`].
#[cfg(feature = "terminal-images")]
struct NativePaint {
    scene: DesiredScene,
    committed: Option<Rc<CommittedPlans>>,
    /// The terminal pane being painted, and whether what is around it allows native layers.
    owner: NodeId,
    layers: bool,
    supported: bool,
    deferred: bool,
}

#[cfg(feature = "terminal-images")]
impl Default for NativePaint {
    fn default() -> Self {
        Self {
            scene: DesiredScene::new(true, None),
            committed: None,
            owner: NodeId::INVALID,
            layers: true,
            supported: true,
            deferred: false,
        }
    }
}

impl ImagePaintState {
    /// The state to paint a frame, or the `partial` regions of one, for `target`.
    pub(crate) fn begin(target: &ImageTarget, partial: Option<&[Rect]>) -> Self {
        if let Some(cell) = target.host_cell() {
            let areas = partial.map(|regions| {
                let areas = regions.iter().copied();
                areas
                    .map(crate::backend::ratatui_backend::common::to_ratatui_rect)
                    .collect()
            });
            return Self {
                host: Some(SceneRecorder::new(cell, areas)),
                ..Self::default()
            };
        }
        #[cfg(feature = "terminal-images")]
        {
            if target.captures() {
                return Self {
                    capture_images: Some(Vec::new()),
                    ..Self::default()
                };
            }
            super::begin_kitty_frame();
            if let Some(regions) = partial {
                super::begin_partial_image_scene(regions);
            }
            let terminal = target.as_terminal();
            let owners = terminal
                .filter(|_| partial.is_none())
                .and_then(|target| target.alive_owners.as_deref().cloned());
            Self {
                native: NativePaint {
                    scene: DesiredScene::new(partial.is_none(), owners),
                    committed: terminal.and_then(|target| target.committed.clone()),
                    supported: terminal.is_some_and(TerminalTarget::native),
                    ..NativePaint::default()
                },
                ..Self::default()
            }
        }
        #[cfg(not(feature = "terminal-images"))]
        {
            let _ = (target, partial);
            Self::default()
        }
    }

    /// Leave what the paint made of its images with `target`, and `buffer` as it would be without
    /// them.
    pub(crate) fn finish(self, target: &ImageTarget, buffer: &mut crate::render::buffer::Buffer) {
        if let Some(host) = self.host {
            target.finish_host(host.finish(buffer));
            return;
        }
        let _ = buffer;
        #[cfg(feature = "terminal-images")]
        match self.capture_images {
            Some(drawn) => target.finish_capture(drawn),
            None => {
                if let Some(target) = target.as_terminal() {
                    target.finish(self.native.scene, self.native.deferred);
                }
            }
        }
        #[cfg(not(feature = "terminal-images"))]
        let _ = target;
    }

    /// The cell size of a host that draws images itself, when this paints for one.
    pub(crate) fn host_cell(&self) -> Option<PixelSize> {
        self.host.as_ref().map(SceneRecorder::cell)
    }

    /// Record an image for a host that draws it, over the cells of `clip` that nothing above them
    /// is known to cover.
    pub(super) fn record_host_image(
        &mut self,
        buffer: &mut crate::render::buffer::Buffer,
        owner: NodeId,
        image: HostImage,
        clip: crate::render::layout::Rect,
        keeps_text: bool,
    ) {
        let Some(mut host) = self.host.take() else {
            return;
        };
        let cells = host.layout_cells(image.dest);
        let cell = host.cell();
        let recolor = self.backdrop_mask_for(cells).map(|mask| Recolor {
            mask,
            origin: (
                i32::from(cells.x) * cell.width as i32,
                i32::from(cells.y) * cell.height as i32,
            ),
        });
        #[cfg(feature = "terminal-images")]
        let holes = self.combined_occlusions();
        #[cfg(not(feature = "terminal-images"))]
        let holes: [crate::render::layout::Rect; 0] = [];
        host.begin_owner(owner);
        host.record(buffer, owner, image, recolor, clip, &holes, keeps_text);
        self.host = Some(host);
    }

    /// Paint the images of terminal pane `owner` next.
    #[cfg(feature = "terminal-images")]
    pub(crate) fn begin_owner(&mut self, owner: NodeId, layers: bool) {
        self.native.owner = owner;
        self.native.layers = layers;
        if let Some(host) = &mut self.host {
            host.begin_owner(owner);
        } else if !self.capturing_images() {
            self.native.scene.begin_owner(owner);
        }
    }

    /// Leave the terminal pane [`Self::begin_owner`] named.
    #[cfg(feature = "terminal-images")]
    pub(crate) fn end_owner(&mut self) {
        self.native.owner = NodeId::INVALID;
        self.native.layers = true;
        self.uncertain_layers.clear();
    }

    /// Whether images may be placed on the host's own layers rather than as cells.
    #[cfg(feature = "terminal-images")]
    pub(super) fn native_layers(&self) -> bool {
        self.native.supported && self.native.layers
    }

    #[cfg(feature = "terminal-images")]
    pub(crate) fn set_uncertain_layers(&mut self, layers: Vec<crate::render::layout::Rect>) {
        self.uncertain_layers = layers;
    }

    #[cfg(feature = "terminal-images")]
    pub(super) fn uncertain_layers(&self) -> &[crate::render::layout::Rect] {
        &self.uncertain_layers
    }

    /// Whether this paints part of a frame in which the host shows the owner natively.
    #[cfg(feature = "terminal-images")]
    pub(super) fn keeps_committed_owner(&self) -> bool {
        !self.capturing_images()
            && self.partial()
            && self
                .native
                .committed
                .as_ref()
                .is_some_and(|plans| plans.contains_key(&self.native.owner))
    }

    #[cfg(feature = "terminal-images")]
    pub(super) fn partial(&self) -> bool {
        !self.capturing_images() && !self.native.scene.is_full()
    }

    /// The plan the host shows the owner by.
    #[cfg(feature = "terminal-images")]
    pub(super) fn committed_plan(&self) -> Option<TerminalGraphicsPlan> {
        let plans = self.native.committed.as_ref()?;
        plans.get(&self.native.owner).cloned()
    }

    /// A partial paint may only replace an owner's scene when it can describe all visible regions.
    /// Otherwise leave the committed scene and its source revision intact until a complete paint.
    #[cfg(feature = "terminal-images")]
    pub(super) fn defer_owner(&mut self) {
        self.native.scene.remove_owner(self.native.owner);
    }

    /// Ask for a complete paint, which presents what this one deferred.
    #[cfg(feature = "terminal-images")]
    pub(super) fn request_complete_paint(&mut self) {
        self.native.deferred = true;
    }

    #[cfg(feature = "terminal-images")]
    pub(super) fn stage_plan(&mut self, plan: TerminalGraphicsPlan) {
        self.native.scene.stage_plan(self.native.owner, plan);
    }

    #[cfg(feature = "terminal-images")]
    pub(super) fn stage(
        &mut self,
        source: &crate::widgets::TerminalImagePlacement,
        regions: &[NativeRegion],
    ) {
        self.native.scene.stage(self.native.owner, source, regions);
    }

    /// Install the backdrops that will recolor cells painted from here on in this frame.
    pub(crate) fn set_backdrops(&mut self, backdrops: Vec<ImageBackdrop>) {
        self.backdrops = backdrops;
    }

    /// Install the pending passes and `Local` modal occlusions for the layer about to draw.
    pub(crate) fn set_pending_effects(&mut self, layer: PendingImageLayer) {
        self.pending_effects = layer.effects;
        self.pending_occlusions = layer.occlusions;
        self.layer_draws_images = layer.draws_images;
    }

    /// Clear remaining pending passes at the end of a layer.
    pub(crate) fn clear_pending_effects(&mut self) {
        self.pending_effects.clear();
        self.pending_occlusions.clear();
        self.layer_draws_images = false;
    }

    /// Drop passes and local-modal occlusions owned by `node` once it has run (or skipped) them.
    pub(crate) fn image_effects_applied(&mut self, node: NodeId) {
        if !self.pending_effects.is_empty() {
            self.pending_effects.retain(|effect| effect.node != node);
        }
        if !self.pending_occlusions.is_empty() {
            self.pending_occlusions.retain(|&(owner, _)| owner != node);
        }
    }

    /// Whether the layer currently painting contains any image-drawing widget.
    pub(crate) fn layer_draws_images(&self) -> bool {
        self.layer_draws_images
    }

    /// Rects that `Local` modals still to draw in this layer will cover.
    #[cfg(all(test, feature = "terminal-images"))]
    pub(crate) fn pending_occlusions(&self) -> Vec<crate::render::layout::Rect> {
        self.pending_occlusions
            .iter()
            .map(|&(_, rect)| rect)
            .collect()
    }

    /// The layers that will recolor part of an image laid out over `area`, if any: passes still
    /// to come in the current layer, followed by backdrops of overlays above it.
    pub(crate) fn backdrop_mask_for(&self, area: Rect) -> Option<std::sync::Arc<BackdropMask>> {
        if area.is_empty() {
            return None;
        }
        let (x0, y0) = (i32::from(area.x), i32::from(area.y));
        let (x1, y1) = (x0 + i32::from(area.w), y0 + i32::from(area.h));
        let mut layers = Vec::new();
        let mut add = |backdrop: &ImageBackdrop| {
            if layers.len() == MAX_BACKDROP_LAYERS {
                return;
            }
            let left = x0.max(i32::from(backdrop.rect.x));
            let top = y0.max(i32::from(backdrop.rect.y));
            let right = x1.min(i32::from(backdrop.rect.right()));
            let bottom = y1.min(i32::from(backdrop.rect.bottom()));
            if left < right && top < bottom {
                let covered = crate::render::layout::Rect::new(
                    (left - x0) as u16,
                    (top - y0) as u16,
                    (right - left) as u16,
                    (bottom - top) as u16,
                );
                let mut exclusions = Vec::new();
                for hole in &backdrop.exclusions {
                    let hl = left.max(i32::from(hole.x));
                    let ht = top.max(i32::from(hole.y));
                    let hr = right.min(i32::from(hole.right()));
                    let hb = bottom.min(i32::from(hole.bottom()));
                    if hl < hr && ht < hb {
                        exclusions.push(crate::render::layout::Rect::new(
                            (hl - x0) as u16,
                            (ht - y0) as u16,
                            (hr - hl) as u16,
                            (hb - ht) as u16,
                        ));
                    }
                }
                if !exclusions.is_empty() {
                    let covered_rect = Rect {
                        x: covered.x as i16,
                        y: covered.y as i16,
                        w: covered.width,
                        h: covered.height,
                    };
                    let hole_rects: Vec<Rect> = exclusions
                        .iter()
                        .map(|hole| Rect {
                            x: hole.x as i16,
                            y: hole.y as i16,
                            w: hole.width,
                            h: hole.height,
                        })
                        .collect();
                    if crate::backend::ratatui_backend::render::subtract_rects(
                        covered_rect,
                        &hole_rects,
                    )
                    .is_empty()
                    {
                        return;
                    }
                }
                layers.push(BackdropMaskLayer {
                    rect: covered,
                    exclusions,
                    effect: backdrop.effect.clone(),
                });
            }
        };
        for effect in &self.pending_effects {
            add(&effect.backdrop);
        }
        for backdrop in &self.backdrops {
            add(backdrop);
        }
        (!layers.is_empty()).then(|| {
            std::sync::Arc::new(BackdropMask {
                columns: area.w,
                rows: area.h,
                layers,
            })
        })
    }

    /// The backdrops to dim an image's pixels under before encoding it for `protocol`.
    ///
    /// Half blocks are cells, which the backdrop dims itself; dimming their pixels too would dim
    /// them twice.
    pub(crate) fn live_backdrop_mask(
        &self,
        area: Rect,
        protocol: ImageProtocol,
    ) -> Option<std::sync::Arc<BackdropMask>> {
        if matches!(protocol, ImageProtocol::Halfblocks) {
            return None;
        }
        self.backdrop_mask_for(area)
    }

    /// Install the frame's initial occlusion list and reset painted-placeholder tracking.
    #[cfg(feature = "terminal-images")]
    pub(crate) fn set_occlusions(&mut self, rects: Vec<crate::render::layout::Rect>) {
        self.occlusions = rects;
        self.painted_occlusions.clear();
        self.placeholders_painted = false;
    }

    /// Replace active occlusions mid-frame while preserving painted-placeholder bookkeeping.
    #[cfg(feature = "terminal-images")]
    pub(crate) fn replace_occlusions(&mut self, rects: Vec<crate::render::layout::Rect>) {
        self.occlusions = rects;
    }

    /// Append scoped occlusions and return the previous length for [`Self::truncate_occlusions`].
    #[cfg(feature = "terminal-images")]
    pub(crate) fn push_occlusions(
        &mut self,
        rects: impl IntoIterator<Item = crate::render::layout::Rect>,
    ) -> usize {
        let original_len = self.occlusions.len();
        self.occlusions.extend(rects);
        original_len
    }

    /// Restore the occlusion list to a mark returned by [`Self::push_occlusions`].
    #[cfg(feature = "terminal-images")]
    pub(crate) fn truncate_occlusions(&mut self, original_len: usize) {
        self.occlusions.truncate(original_len);
    }

    /// Active occlusions combined with any `Local` modals still to draw in this layer.
    #[cfg(feature = "terminal-images")]
    pub(crate) fn combined_occlusions(&self) -> Cow<'_, [crate::render::layout::Rect]> {
        if self.pending_occlusions.is_empty() {
            return Cow::Borrowed(&self.occlusions);
        }
        let mut holes = Vec::with_capacity(self.occlusions.len() + self.pending_occlusions.len());
        holes.extend_from_slice(&self.occlusions);
        holes.extend(self.pending_occlusions.iter().map(|&(_, rect)| rect));
        Cow::Owned(holes)
    }

    /// Whether every cell of `area` is covered by active or pending occlusions.
    #[cfg(feature = "terminal-images")]
    pub(crate) fn area_fully_occluded(&self, area: crate::render::layout::Rect) -> bool {
        if area.width == 0 || area.height == 0 {
            return false;
        }
        let holes = self.combined_occlusions();
        if holes.is_empty() {
            return false;
        }
        let right = area.x.saturating_add(area.width);
        (area.y..area.y.saturating_add(area.height))
            .all(|y| uncovered_x_spans(area.x, right, y, &holes).is_empty())
    }

    #[cfg(feature = "terminal-images")]
    pub(crate) fn mark_placeholders_painted(&mut self) {
        self.placeholders_painted = true;
    }

    #[cfg(feature = "terminal-images")]
    pub(crate) fn placeholders_painted(&self) -> bool {
        self.placeholders_painted
    }

    #[cfg(feature = "terminal-images")]
    pub(crate) fn record_painted_holes(
        &mut self,
        area: crate::render::layout::Rect,
        holes: &[crate::render::layout::Rect],
    ) {
        for &hole in holes {
            let intersection = area.intersection(hole);
            if intersection.width > 0
                && intersection.height > 0
                && !self.painted_occlusions.contains(&intersection)
            {
                self.painted_occlusions.push(intersection);
            }
        }
    }

    #[cfg(feature = "terminal-images")]
    pub(crate) fn painted_occlusions(&self) -> &[crate::render::layout::Rect] {
        &self.painted_occlusions
    }

    #[cfg(feature = "terminal-images")]
    pub(crate) fn capturing_images(&self) -> bool {
        self.capture_images.is_some()
    }

    #[cfg(feature = "terminal-images")]
    pub(super) fn push_capture_draw(
        &mut self,
        area: crate::render::layout::Rect,
        pixels: Arc<image::DynamicImage>,
        z_index: i32,
    ) -> Option<usize> {
        let drawn = self.capture_images.as_mut()?;
        (drawn.len() < super::CAPTURE_IMAGE_LIMIT).then(|| {
            drawn.push(CaptureImageDraw {
                area,
                pixels,
                underlays: Vec::new(),
                z_index,
                symbols: Vec::new(),
            });
            drawn.len() - 1
        })
    }

    #[cfg(feature = "terminal-images")]
    pub(super) fn capture_draw(&self, index: usize) -> Option<&CaptureImageDraw> {
        self.capture_images.as_ref()?.get(index)
    }

    #[cfg(feature = "terminal-images")]
    pub(super) fn capture_draw_mut(&mut self, index: usize) -> Option<&mut CaptureImageDraw> {
        self.capture_images.as_mut()?.get_mut(index)
    }
}
