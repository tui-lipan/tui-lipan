//! Stable ordinary placements for composed image rows and tiles.
use super::*;

type SpanKey = (u32, (i32, i32), (u16, u16, u16), (u32, u32, u32, u32));
struct SpanId {
    id: u32,
    upload: std::sync::Weak<KittyUpload>,
    used: bool,
}

#[derive(Default)]
struct PaintExtent {
    partial: bool,
    regions: Vec<crate::render::layout::Rect>,
}

thread_local! {
    static SPAN_IDS: RefCell<HashMap<SpanKey, SpanId>> = RefCell::default();
    static PAINT: RefCell<PaintExtent> = RefCell::default();
}

pub(super) fn begin_frame() {
    PAINT.with(|slot| *slot.borrow_mut() = PaintExtent::default());
    // Full/partial extent is established after begin_frame. Prune unused identities only once
    // a complete paint has staged every visible row; partial paints leave other rows untouched.
    SPAN_IDS.with(|slot| {
        slot.borrow_mut().retain(|_, entry| {
            entry.used = false;
            entry.upload.strong_count() != 0
        });
    });
}

pub(super) fn begin_partial_frame(regions: &[Rect]) {
    PAINT.with(|slot| {
        *slot.borrow_mut() = PaintExtent {
            partial: true,
            regions: regions.iter().copied().map(to_buffer_rect).collect(),
        };
    });
}

/// Two crops of one image can share an anchor, so the crop is part of the identity too.
fn span_id(
    upload: &Arc<KittyUpload>,
    image: u32,
    origin: (i32, i32),
    span: (u16, u16, u16),
    crop: crate::widgets::TerminalImageCrop,
) -> u32 {
    SPAN_IDS.with(|slot| {
        let mut ids = slot.borrow_mut();
        let crop = (crop.x, crop.y, crop.width, crop.height);
        let entry = ids
            .entry((image, origin, span, crop))
            .or_insert_with(|| SpanId {
                id: NEXT_KITTY_PLACEMENT.with(|next| {
                    let id = next.get().wrapping_add(1).max(1);
                    next.set(id);
                    id
                }),
                upload: Arc::downgrade(upload),
                used: true,
            });
        entry.used = true;
        entry.upload = Arc::downgrade(upload);
        entry.id
    })
}

/// Preserve the source-to-cell mapping when a partial horizontal paint splits an old row.
#[derive(Clone, Copy)]
pub(super) struct RowGeometry {
    pub image: u32,
    pub origin: (i32, i32),
    /// The source pixels shown, and the cells they are stretched over from `origin`.
    pub crop: crate::widgets::TerminalImageCrop,
    pub cells: (u16, u16),
    pub z: i32,
    pub span: (u16, u16, u16),
}

impl RowGeometry {
    pub(super) fn placement(self, upload: Arc<KittyUpload>) -> Arc<KittyPlacement> {
        let (left, right, y) = self.span;
        let p = span_id(&upload, self.image, self.origin, self.span, self.crop);
        let (crop, cols, rows) = (
            self.crop,
            u32::from(self.cells.0.max(1)),
            u32::from(self.cells.1.max(1)),
        );
        let x = (i32::from(left) - self.origin.0) as u32;
        let row = (i32::from(y) - self.origin.1) as u32;
        // Kitty reads a zero width or height as the whole image, so a row keeps at least a pixel.
        let sx = crop.x + x * crop.width / cols;
        let sy = crop.y + row * crop.height / rows;
        let ex = (crop.x + (x + u32::from(right - left)) * crop.width / cols).max(sx + 1);
        let ey = (crop.y + (row + 1) * crop.height / rows).max(sy + 1);
        Arc::new(KittyPlacement {
            id: KittyPlacementId {
                image: self.image,
                placement: p,
            },
            geometry: Some(self),
            anchor: (left, y),
            command: format!(
                "\x1b_Ga=p,q=2,i={},p={p},x={sx},y={sy},w={},h={},c={},r=1,z={},C=1;\x1b\\",
                self.image,
                ex - sx,
                ey - sy,
                right - left,
                self.z,
            ),
            upload,
        })
    }
}

// Identify the placement by its protocol IDs. Only retirements need a delete string.
type Placements = HashMap<KittyPlacementId, Arc<KittyPlacement>>;

/// Only a successful, undiscarded flush confirms a placement. Keep attempted writes too, since a
/// failed frame may already have reached the host and needs cleanup if the desired scene changes.
#[derive(Default)]
pub(crate) struct HostComposedScene {
    confirmed: Placements,
    attempted: Placements,
    pending: Option<(Placements, usize, bool)>,
    /// Whether the pending scene came from a complete paint, which alone can show that an image
    /// has no placement left. A partial paint never stages the rows it did not repaint.
    pending_complete: bool,
}

impl HostComposedScene {
    /// With no current or retained Kitty work, text can go straight to the
    /// writer. Even an empty diff must still retire or retry old placements.
    pub(crate) fn needs_preparation(&self) -> bool {
        !self.confirmed.is_empty()
            || !self.attempted.is_empty()
            || self.pending.is_some()
            || PENDING_KITTY_UPLOADS.with(|uploads| !uploads.borrow().is_empty())
            || PENDING_KITTY_PLACEMENTS.with(|placements| !placements.borrow().is_empty())
            || SPAN_IDS.with(|ids| !ids.borrow().is_empty())
    }

    pub(crate) fn prepare(
        &mut self,
        draw: &mut PreparedKittyDraw<'_>,
        epoch: usize,
        known: &HostKittyUploads,
    ) -> Vec<String> {
        let recovering = !self.attempted.is_empty()
            && self
                .pending
                .as_ref()
                .is_none_or(|(_, e, ready)| *e != epoch || !ready);
        let active = self
            .pending
            .as_ref()
            .filter(|(_, e, ready)| *e == epoch && *ready)
            .map_or(&self.confirmed, |(placements, _, _)| placements);
        let anchors = outgoing_anchors(draw);
        let mut next = surviving_placements(draw, active, &anchors);
        PAINT.with(|slot| {
            let paint = slot.borrow();
            self.pending_complete = !paint.partial;
            if paint.partial {
                if !active.is_empty() {
                    preserve_unpainted(draw, active, &mut next, &paint.regions);
                }
            } else {
                SPAN_IDS.with(|ids| ids.borrow_mut().retain(|_, entry| entry.used));
            }
        });
        restore_retained(draw, active, &next, known, recovering);
        if !recovering && !draw.placements.is_empty() && !active.is_empty() {
            suppress_unchanged(draw, active, known, &anchors);
        }
        let deletes = self
            .confirmed
            .keys()
            .chain(self.attempted.keys())
            .filter(|key| !next.contains_key(*key))
            .copied()
            .collect::<HashSet<_>>();
        self.attempted.extend(
            next.iter()
                .map(|(id, placement)| (*id, Arc::clone(placement))),
        );
        self.pending = Some((next, epoch, false));
        deletes
            .into_iter()
            .map(|KittyPlacementId { image, placement }| {
                format!("\x1b_Ga=d,q=2,d=i,i={image},p={placement};\x1b\\")
            })
            .collect()
    }

    pub(crate) fn drawn(&mut self) {
        if let Some((_, _, ready)) = &mut self.pending {
            *ready = true;
        }
    }

    pub(crate) fn invalidate(&mut self) {
        self.attempted.extend(self.confirmed.drain());
        self.pending = None;
    }

    /// Returns the images that no longer have a confirmed placement. A host may evict such an
    /// image to stay within its storage limit, so the next placement must upload it again.
    pub(crate) fn flushed(&mut self, success: bool, epoch: usize) -> Vec<u32> {
        let Some((next, written_epoch, ready)) = self.pending.take() else {
            return Vec::new();
        };
        if !(success && ready && epoch == written_epoch) {
            return Vec::new();
        }
        let placed = placed_images(&next);
        let unplaced = if self.pending_complete {
            placed_images(&self.confirmed)
                .difference(&placed)
                .copied()
                .collect()
        } else {
            Vec::new()
        };
        self.confirmed = next;
        self.attempted.clear();
        unplaced
    }
}

fn placed_images(placements: &Placements) -> HashSet<u32> {
    placements
        .values()
        .filter_map(|placement| placement.upload.cache_key.get().map(|(id, _)| *id))
        .collect()
}

// A diff may contain thousands of text cells and only a few placement
// anchors. Index just those anchors, once for both retention and suppression.
type Anchors = HashMap<(u16, u16), (usize, usize)>;

fn outgoing_anchors(draw: &PreparedKittyDraw<'_>) -> Anchors {
    PENDING_KITTY_PLACEMENTS.with(|slot| {
        let pending = slot.borrow();
        let cells = &draw.cells;
        if pending.is_empty() || cells.is_empty() {
            return Anchors::new();
        }
        // The terminal emits unique cells in row order, including for patches.
        if cells.is_sorted_by(|a, b| (a.1, a.0) < (b.1, b.0)) {
            return pending
                .keys()
                .filter_map(|&(x, y)| {
                    let i = cells
                        .binary_search_by_key(&(y, x), |cell| (cell.1, cell.0))
                        .ok()?;
                    Some(((x, y), (i, i)))
                })
                .collect();
        }
        // Direct draws may revisit a coordinate. The last write determines
        // visibility and the first is where we suppress redundant placement.
        let mut anchors = Anchors::new();
        for (i, &(x, y, _)) in cells.iter().enumerate() {
            if pending.contains_key(&(x, y)) {
                anchors.entry((x, y)).or_insert((i, i)).1 = i;
            }
        }
        anchors
    })
}

fn surviving_placements(
    draw: &PreparedKittyDraw<'_>,
    active: &Placements,
    anchors: &Anchors,
) -> Placements {
    PENDING_KITTY_PLACEMENTS.with(|slot| {
        slot.borrow()
            .values()
            .flatten()
            .filter(|placement| match anchors.get(&placement.anchor) {
                Some(&(_, last)) => draw
                    .command_index(last)
                    .is_some_and(|i| draw.commands[i].1.symbol().contains(&placement.command)),
                None => active.get(&placement.id).is_some_and(|old| {
                    old.anchor == placement.anchor && old.command == placement.command
                }),
            })
            .map(|placement| (placement.id, Arc::clone(placement)))
            .collect()
    })
}

fn preserve_unpainted(
    draw: &PreparedKittyDraw<'_>,
    active: &Placements,
    next: &mut Placements,
    regions: &[crate::render::layout::Rect],
) {
    let mut damage = regions.to_vec();
    // Explicit regions include repainted-but-unchanged cells. Outgoing cells and staged spans
    // also cover direct backend users and row draws without an explicit region list.
    // A row of changed text cuts one hole. Never bridge gaps between edits.
    for &(x, y, _) in &draw.cells {
        if let Some(last) = damage.last_mut()
            && last.y == y
            && last.height == 1
            && last.right() == x
        {
            last.width = last.width.saturating_add(1);
        } else {
            damage.push(crate::render::layout::Rect::new(x, y, 1, 1));
        }
    }
    damage.extend(next.values().filter_map(|p| p.geometry).map(|geometry| {
        let (left, right, y) = geometry.span;
        crate::render::layout::Rect::new(left, y, right - left, 1)
    }));
    for (key, placement) in active {
        if next.contains_key(key) {
            continue;
        }
        let Some(geometry) = placement.geometry else {
            continue;
        };
        let (left, right, y) = geometry.span;
        for (start, end) in uncovered_x_spans(left, right, y, &damage) {
            let retained = if (start, end) == (left, right) {
                Arc::clone(placement)
            } else {
                RowGeometry {
                    span: (start, end, y),
                    ..geometry
                }
                .placement(Arc::clone(&placement.upload))
            };
            next.insert(retained.id, retained);
        }
    }
}

fn restore_retained(
    draw: &mut PreparedKittyDraw<'_>,
    active: &Placements,
    next: &Placements,
    known: &HostKittyUploads,
    recovering: bool,
) {
    let uploaded: HashSet<_> = draw
        .placements
        .iter()
        .filter(|placement| {
            !known.contains(&placement.upload)
                && draw
                    .uploads
                    .iter()
                    .any(|upload| Arc::ptr_eq(upload, &placement.upload))
        })
        .filter_map(|placement| placement.geometry.map(|geometry| geometry.image))
        .collect();
    let staged: HashSet<_> = draw
        .placements
        .iter()
        .map(|placement| placement.id)
        .collect();
    for (key, placement) in next {
        if !staged.contains(key)
            && (recovering
                || !active.contains_key(key)
                || placement
                    .geometry
                    .is_some_and(|geometry| uploaded.contains(&geometry.image)))
        {
            // Uploads replace all placements of that image ID. Restore preserved rows only after
            // drawing the cells containing those uploads, with an absolute cursor position.
            let (x, y) = placement.anchor;
            draw.restored_placements.push(format!(
                "\x1b[s\x1b[{};{}H{}\x1b[u",
                y + 1,
                x + 1,
                placement.command,
            ));
        }
    }
}

fn suppress_unchanged(
    draw: &mut PreparedKittyDraw<'_>,
    active: &Placements,
    known: &HostKittyUploads,
    anchors: &Anchors,
) {
    for placement in &draw.placements {
        if (known.contains(&placement.upload)
            || placement
                .upload
                .transmit
                .lock()
                .is_ok_and(|upload| upload.is_none()))
            && active.get(&placement.id).is_some_and(|old| {
                old.anchor == placement.anchor && old.command == placement.command
            })
            && let Some(&(index, _)) = anchors.get(&placement.anchor)
            && let Some(i) = draw.command_index(index)
        {
            let cell = &mut draw.commands[i].1;
            let symbol = cell.symbol().replace(&placement.command, "");
            cell.replace_glyph(&symbol);
        }
    }
}
