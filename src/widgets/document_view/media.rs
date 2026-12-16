//! Images supplement the formatted line. Its links remain the canonical text for
//! selection, accessibility and navigation, even when the preview cannot be shown.
use super::node::{DocumentVisualLine, VisualLineKind};
use std::rc::Rc;
use std::sync::Arc;

/// An immutable still preview for a document. Clones share the decoded pixels.
#[derive(Clone)]
pub struct DocumentImage {
    #[cfg(feature = "image")]
    pub(crate) node: Rc<crate::widgets::internal::ImageNode>,
    aspect: f64,
    bounds: (u16, u16),
}

impl DocumentImage {
    /// Decode trusted, app-supplied image bytes once. Returns None for invalid
    /// data or without the image feature. Animated formats show a still frame.
    pub fn from_bytes(bytes: impl Into<Arc<[u8]>>) -> Option<Self> {
        #[cfg(not(feature = "image"))]
        {
            let _ = bytes;
            None
        }
        #[cfg(feature = "image")]
        {
            use crate::widgets::{Image, ImageFit, internal::ImageNode};
            let bytes = bytes.into();
            let picture = image::load_from_memory(&bytes).ok()?;
            let aspect = f64::from(picture.width()) / f64::from(picture.height());
            let mut node = ImageNode::from(Image::from_bytes(bytes).fit(ImageFit::Scale));
            node.decoded = Some(Arc::new(picture));
            Some(Self {
                node: Rc::new(node),
                aspect,
                bounds: (48, 12),
            })
        }
    }

    /// Maximum (columns, rows), default (48, 12). Zero on either axis hides the preview.
    pub fn max_size(mut self, bounds: (u16, u16)) -> Self {
        self.bounds = bounds;
        self
    }

    fn size(&self, available: u16) -> Option<(u16, u16)> {
        let (w, h) = self.bounds;
        let w = w.min(available);
        if w == 0 || h == 0 {
            return None;
        }
        // Two vertical samples per cell, as in the half-block renderer.
        let width = w
            .min((f64::from(h) * 2. * self.aspect).round() as u16)
            .max(1);
        let height = h
            .min((f64::from(width) / (2. * self.aspect)).ceil() as u16)
            .max(1);
        Some((width, height))
    }
}

type Resolve = dyn Fn(&str) -> Option<DocumentImage>;

/// A snapshot of the app's image catalog. Keep a clone across renders and
/// replace it when assets change. A lookup can run during measurement as well
/// as layout, so it should be deterministic, inexpensive and free of I/O.
#[derive(Clone)]
pub struct DocumentImageResolver {
    resolve: Rc<Resolve>,
    pub(super) id: u64,
}

impl DocumentImageResolver {
    /// Look up an image destination. Return None to leave the link alone.
    pub fn new(resolve: impl Fn(&str) -> Option<DocumentImage> + 'static) -> Self {
        // Layout caches outlive individual closures. An allocation address can be reused.
        thread_local! { static NEXT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) }; }
        let id = NEXT.with(|next| {
            next.set(next.get().wrapping_add(1));
            next.get()
        });
        Self {
            resolve: Rc::new(resolve),
            id,
        }
    }

    pub(super) fn insert_previews(
        &self,
        lines: Vec<DocumentVisualLine>,
        available: u16,
        mut widest: u16,
    ) -> (Vec<DocumentVisualLine>, u16) {
        let mut output = Vec::with_capacity(lines.len());
        let mut lines = lines.into_iter().peekable();
        let mut resolved = rustc_hash::FxHashMap::default();
        let mut pending = Vec::new();
        while let Some(line) = lines.next() {
            let source_line = line.source_line;
            if let VisualLineKind::Text { links, .. }
            | VisualLineKind::BlockQuoteLine { links, .. } = &line.kind
            {
                for link in links.iter().filter(|link| link.is_image) {
                    // A long alt label can span many wrapped rows.
                    if pending
                        .last()
                        .is_none_or(|(origin, _)| *origin != link.origin)
                    {
                        pending.push((link.origin, link.url.clone()));
                    }
                }
            }
            output.push(line);
            if lines
                .peek()
                .is_some_and(|next| next.source_line == source_line)
            {
                continue;
            }
            for (origin, url) in pending.drain(..) {
                let Some(image) = resolved
                    .entry(url.clone())
                    .or_insert_with(|| (self.resolve)(&url))
                else {
                    continue;
                };
                let Some((width, height)) = image.size(available) else {
                    continue;
                };
                widest = widest.max(width);
                let preview = Rc::new(Preview {
                    #[cfg(feature = "image")]
                    image: image.clone(),
                    url,
                    origin,
                    width,
                    height,
                    #[cfg(feature = "image")]
                    cells: Default::default(),
                });
                output.extend((0..height).map(|row| DocumentVisualLine {
                    source_line,
                    kind: VisualLineKind::ImageRow {
                        preview: preview.clone(),
                        row,
                    },
                }));
            }
        }
        (output, widest)
    }
}

pub(crate) struct Preview {
    #[cfg(feature = "image")]
    pub image: DocumentImage,
    pub url: Arc<str>,
    pub origin: usize,
    pub width: u16,
    pub height: u16,
    #[cfg(feature = "image")]
    pub cells: std::cell::OnceCell<image::RgbaImage>,
}

impl std::fmt::Debug for Preview {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Preview")
            .field("url", &self.url)
            .field("size", &(self.width, self.height))
            .finish_non_exhaustive()
    }
}
