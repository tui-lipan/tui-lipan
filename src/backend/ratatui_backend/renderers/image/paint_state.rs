//! Explicit per-frame image paint state carried through a render pass.
//!
//! Replaces the thread-local occlusion, backdrop, pending-effect, and capture-recording
//! guards so every paint pass owns its own state and nested renders cannot interfere.

#[cfg(feature = "terminal-images")]
use std::borrow::Cow;
#[cfg(feature = "terminal-images")]
use std::sync::Arc;

use crate::backend::ratatui_backend::renderers::image_effects::{
    PendingImageEffect, PendingImageLayer,
};
use crate::core::node::NodeId;
use crate::style::Rect;
use crate::widgets::ImageProtocol;

use super::{BackdropMask, ImageBackdrop, MAX_BACKDROP_LAYERS};
#[cfg(feature = "terminal-images")]
use super::{CaptureImageDraw, uncovered_x_spans};

/// Image-related state accumulated and scoped while painting a single frame.
#[derive(Default)]
pub(crate) struct ImagePaintState {
    backdrops: Vec<ImageBackdrop>,
    pending_effects: Vec<PendingImageEffect>,
    pending_occlusions: Vec<(NodeId, ratatui::layout::Rect)>,
    layer_draws_images: bool,
    #[cfg(feature = "terminal-images")]
    occlusions: Vec<ratatui::layout::Rect>,
    #[cfg(feature = "terminal-images")]
    painted_occlusions: Vec<ratatui::layout::Rect>,
    #[cfg(feature = "terminal-images")]
    placeholders_painted: bool,
    #[cfg(feature = "terminal-images")]
    capture_images: Option<Vec<CaptureImageDraw>>,
}

impl ImagePaintState {
    /// Start an explicit paint state that records images for headless frame capture
    /// instead of encoding them for a host terminal.
    #[cfg(feature = "terminal-images")]
    pub(crate) fn for_capture() -> Self {
        Self {
            capture_images: Some(Vec::new()),
            ..Self::default()
        }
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
    pub(crate) fn pending_occlusions(&self) -> Vec<ratatui::layout::Rect> {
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
                let covered = ratatui::layout::Rect::new(
                    (left - x0) as u16,
                    (top - y0) as u16,
                    (right - left) as u16,
                    (bottom - top) as u16,
                );
                layers.push((covered, backdrop.effect.clone()));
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
    pub(crate) fn set_occlusions(&mut self, rects: Vec<ratatui::layout::Rect>) {
        self.occlusions = rects;
        self.painted_occlusions.clear();
        self.placeholders_painted = false;
    }

    /// Replace active occlusions mid-frame while preserving painted-placeholder bookkeeping.
    #[cfg(feature = "terminal-images")]
    pub(crate) fn replace_occlusions(&mut self, rects: Vec<ratatui::layout::Rect>) {
        self.occlusions = rects;
    }

    /// Append scoped occlusions and return the previous length for [`Self::truncate_occlusions`].
    #[cfg(feature = "terminal-images")]
    pub(crate) fn push_occlusions(
        &mut self,
        rects: impl IntoIterator<Item = ratatui::layout::Rect>,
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
    pub(crate) fn combined_occlusions(&self) -> Cow<'_, [ratatui::layout::Rect]> {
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
    pub(crate) fn area_fully_occluded(&self, area: ratatui::layout::Rect) -> bool {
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
        area: ratatui::layout::Rect,
        holes: &[ratatui::layout::Rect],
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
    pub(crate) fn painted_occlusions(&self) -> &[ratatui::layout::Rect] {
        &self.painted_occlusions
    }

    #[cfg(feature = "terminal-images")]
    pub(crate) fn capturing_images(&self) -> bool {
        self.capture_images.is_some()
    }

    #[cfg(feature = "terminal-images")]
    pub(crate) fn take_capture_images(&mut self) -> Vec<CaptureImageDraw> {
        self.capture_images.take().unwrap_or_default()
    }

    #[cfg(feature = "terminal-images")]
    pub(super) fn push_capture_draw(
        &mut self,
        area: ratatui::layout::Rect,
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
