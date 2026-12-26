//! The images of the retained frame, for a host that draws them itself.

use std::collections::HashMap;
use std::rc::Rc;

use crate::render::layout::Rect as RRect;

use crate::core::node::NodeId;
use crate::host::{
    ImagePlacement, ImagePlane, ImageRevision, ImageSourceKey, PixelRect, PixelSize, RecolorArea,
    RecolorKey, RecolorTables, RecoloringId, RegionId, SceneData,
};
use crate::render::renderers::image::{
    CellRun, RecolorLayers, RecordedImage, RecordedScene, SourceIdentity, repaint_runs,
};
use crate::widgets::internal::ImageNode;

/// Names of sources that no longer show, kept so that one coming back, such as the next loop of an
/// animation, is the image a host may still have.
const RETIRED_KEYS: usize = 256;

/// Shared source-key namespace across every surface of a host so no two surfaces emit the same
/// [`ImageSourceKey`] for different images.
#[derive(Default)]
pub(super) struct ImageKeyRegistry {
    /// Each name, with the scene that last showed it.
    keys: HashMap<SourceIdentity, (ImageSourceKey, u64)>,
    next_key: u64,
    /// Each recolor, with the scene that last used it, so that its table is worked out once.
    recolors: HashMap<RecolorKey, (Rc<dyn RecolorTables>, u64)>,
    scenes: u64,
}

impl ImageKeyRegistry {
    fn begin_scene(&mut self) -> u64 {
        self.scenes += 1;
        self.scenes
    }

    fn key_for(&mut self, identity: &SourceIdentity) -> ImageSourceKey {
        if let Some(&(key, _)) = self.keys.get(identity) {
            return key;
        }
        self.next_key += 1;
        ImageSourceKey::new(self.next_key)
    }

    /// Take `shown` as the names of this scene, and keep the most recent of the others.
    fn remember(&mut self, scene: u64, shown: HashMap<SourceIdentity, ImageSourceKey>) {
        let count = shown.len();
        for (identity, key) in shown {
            self.keys.insert(identity, (key, scene));
        }
        if self.keys.len() > count + RETIRED_KEYS {
            let mut retired: Vec<u64> = (self.keys.values())
                .map(|(_, seen)| *seen)
                .filter(|seen| *seen != scene)
                .collect();
            if retired.len() > RETIRED_KEYS {
                retired.sort_unstable();
                let cut = retired[retired.len() - RETIRED_KEYS];
                self.keys.retain(|_, (_, seen)| *seen >= cut);
            }
        }
    }

    /// Keep the recolors of this scene, and the most recent of the others.
    fn retire_recolors(&mut self, scene: u64) {
        let shown = (self.recolors.values())
            .filter(|(_, seen)| *seen == scene)
            .count();
        if self.recolors.len() > shown + RETIRED_KEYS {
            let mut retired: Vec<u64> = (self.recolors.values())
                .map(|(_, seen)| *seen)
                .filter(|seen| *seen != scene)
                .collect();
            if retired.len() > RETIRED_KEYS {
                retired.sort_unstable();
                let cut = retired[retired.len() - RETIRED_KEYS];
                self.recolors.retain(|_, (_, seen)| *seen >= cut);
            }
        }
    }
}

/// What paints recorded for one surface.
#[derive(Default)]
pub(super) struct HostImages {
    images: Vec<RecordedImage>,
}

/// A partial paint could not tell where an image shows now. Only a complete one can.
pub(super) struct NeedsCompletePaint;

impl HostImages {
    /// Take over a paint's images. The scene to present is stale after this, unless nothing was
    /// painted that has any.
    pub(super) fn record(&mut self, scene: RecordedScene) -> Result<(), NeedsCompletePaint> {
        let Some(areas) = &scene.areas else {
            self.images = scene.images;
            return Ok(());
        };
        let mut result = Ok(());
        for owner in scene.owners {
            let painted = scene.images.iter().filter(|image| image.owner.0 == owner);
            if !self.repaint(owner, areas, painted) {
                result = Err(NeedsCompletePaint);
            }
        }
        result
    }

    /// Take over an owner's images from a paint of `areas`, where that says all there is to know:
    /// the images are where they were and nothing, which a partial paint sees only part of,
    /// recolors them.
    fn repaint<'a>(
        &mut self,
        owner: crate::core::node::NodeId,
        areas: &[RRect],
        painted: impl Iterator<Item = &'a RecordedImage> + Clone,
    ) -> bool {
        let recolored = |image: &RecordedImage| image.recolor.is_some();
        let mine = |image: &&mut RecordedImage| image.owner.0 == owner;
        let known = self.images.iter().filter(|image| image.owner.0 == owner);
        let count = known.clone().count();
        let comparable = painted.clone().count() == count
            && known.zip(painted.clone()).all(|(known, painted)| {
                known.same_place(painted) && !recolored(known) && !recolored(painted)
            });
        if !comparable {
            return false;
        }
        for (known, painted) in self.images.iter_mut().filter(mine).zip(painted) {
            known.identity = painted.identity.clone();
            known.revision = painted.revision;
            known.pixels = painted.pixels.clone();
            repaint_runs(&mut known.visible, areas, &painted.visible);
        }
        true
    }

    /// Take a pane's new pixels without a paint: `placements` are what it shows now. `false`, and
    /// nothing taken, unless each is the image recorded at the same place.
    #[cfg(feature = "terminal-images")]
    pub(super) fn refresh(
        &mut self,
        owner: crate::core::node::NodeId,
        placements: &[crate::widgets::TerminalImagePlacement],
        cell: PixelSize,
    ) -> bool {
        let mine = || self.images.iter().filter(|image| image.owner.0 == owner);
        if mine().count() != placements.len() {
            return false;
        }
        let refreshed: Option<Vec<_>> = mine()
            .zip(placements)
            .map(|(image, placement)| image.refreshed(placement, cell))
            .collect();
        let Some(refreshed) = refreshed else {
            return false;
        };
        let mine = self
            .images
            .iter_mut()
            .filter(|image| image.owner.0 == owner);
        for (image, refreshed) in mine.zip(refreshed) {
            image.refresh(refreshed);
        }
        true
    }

    /// Take the frames `Image` widgets show now without a paint. `false`, and nothing taken,
    /// unless each one's recorded picture is the previous frame of the same source, at the size of
    /// this one.
    pub(super) fn next_frames(&mut self, nodes: &[(NodeId, &ImageNode)]) -> bool {
        let mut frames = Vec::with_capacity(nodes.len());
        for (owner, node) in nodes {
            let mine = self.images.iter().enumerate();
            let mine = mine.filter(|(_, image)| image.owner.0 == *owner);
            let mine: Vec<_> = mine.collect();
            let [(index, image)] = mine[..] else {
                return false;
            };
            let Some(frame) = image.next_frame(node) else {
                return false;
            };
            frames.push((index, frame));
        }
        for (index, frame) in frames {
            self.images[index].refresh(frame);
        }
        true
    }

    /// The scene a host draws, which differs from `previous` only where a host would.
    pub(super) fn scene(
        &mut self,
        cell: PixelSize,
        previous: &SceneData,
        registry: &mut ImageKeyRegistry,
    ) -> SceneData {
        let scene_id = registry.begin_scene();
        let mut scene = SceneData::default();
        let mut keys = HashMap::new();
        let mut revisions = HashMap::new();
        let mut order: Vec<_> = self
            .images
            .iter()
            .filter_map(|image| Some((image, pixel_region(image, cell)?)))
            .collect();
        order.sort_by_key(|(image, _)| (image.above_text, image.z));
        for (image, region) in order {
            // One image can show at two revisions, such as a live pane beside a frozen copy of it.
            let revision = *revisions.entry(&image.identity).or_insert(image.revision);
            let identity = if revision == image.revision {
                image.identity.clone()
            } else {
                SourceIdentity::Frozen(Box::new(image.identity.clone()), image.revision)
            };
            let key = *keys
                .entry(identity)
                .or_insert_with_key(|identity| registry.key_for(identity));
            let revision = ImageRevision::new(image.revision);
            let recolored = recoloring(&mut registry.recolors, scene_id, image, cell, &mut scene);
            scene.placements.push(ImagePlacement {
                source: key,
                revision,
                source_rect: image.source_rect,
                dest: image.dest,
                visible: RegionId(u32::try_from(scene.regions.len()).unwrap_or(u32::MAX)),
                plane: if image.above_text {
                    ImagePlane::AboveText
                } else {
                    ImagePlane::BelowText
                },
                z: image.z,
                recolored,
            });
            scene.regions.push(region);
            let pixels = previous
                .placements
                .iter()
                .any(|placement| placement.source == key && placement.revision == revision)
                .then(|| previous.source(key).cloned())
                .flatten()
                .unwrap_or_else(|| image.pixels.clone());
            scene.sources.push((key, pixels));
        }
        scene.sources.sort_by_key(|(key, _)| *key);
        scene.sources.dedup_by_key(|(key, _)| *key);
        scene.recolors.sort_by_key(|(key, _)| *key);
        scene.recolors.dedup_by_key(|(key, _)| *key);
        registry.remember(scene_id, keys);
        registry.retire_recolors(scene_id);
        scene
    }
}

/// Where `image` is recolored, added to `scene` with the recolors it needs, which are kept in
/// `recolors` as used by scene number `current`.
fn recoloring(
    recolors: &mut HashMap<RecolorKey, (Rc<dyn RecolorTables>, u64)>,
    current: u64,
    image: &RecordedImage,
    cell: PixelSize,
    scene: &mut SceneData,
) -> Option<RecoloringId> {
    let areas = image.recolor_areas(cell);
    if areas.is_empty() {
        return None;
    }
    let areas = areas
        .into_iter()
        .map(|(rect, layers)| {
            let key = layers.key();
            let (tables, seen) = recolors
                .entry(key)
                .or_insert_with(|| (RecolorLayers::tables(layers), current));
            *seen = current;
            scene.recolors.push((key, Rc::clone(tables)));
            RecolorArea { rect, recolor: key }
        })
        .collect();
    let id = RecoloringId(u32::try_from(scene.recolorings.len()).unwrap_or(u32::MAX));
    scene.recolorings.push(areas);
    Some(id)
}

/// The part of an image that shows, in pixels. `None` when none of it does.
fn pixel_region(image: &RecordedImage, cell: PixelSize) -> Option<Vec<PixelRect>> {
    let mut rects: Vec<(CellRun, u16)> = Vec::new();
    // The rectangles that reach the row above the one being looked at.
    let mut open: Vec<usize> = Vec::new();
    let mut row = None;
    let mut next_open = Vec::new();
    for &run in &image.visible {
        if row != Some(run.row) {
            let follows = row.is_some_and(|row: u16| row.checked_add(1) == Some(run.row));
            open = if follows {
                std::mem::take(&mut next_open)
            } else {
                next_open.clear();
                Vec::new()
            };
            row = Some(run.row);
        }
        let above = open.iter().copied().find(|&index| {
            let (above, _) = rects[index];
            above.left == run.left && above.right == run.right
        });
        let index = match above {
            Some(index) => {
                rects[index].1 += 1;
                index
            }
            None => {
                rects.push((run, 1));
                rects.len() - 1
            }
        };
        next_open.push(index);
    }
    let span = |start: u16, count: u16, cell: u32, within: i32, length: u32| {
        let start = i64::from(start) * i64::from(cell);
        let end = start + i64::from(count) * i64::from(cell);
        let start = start.max(i64::from(within));
        let end = end.min(i64::from(within) + i64::from(length));
        let size = u32::try_from(end - start).ok().filter(|size| *size > 0)?;
        Some((i32::try_from(start).ok()?, size))
    };
    let region: Vec<_> = rects
        .into_iter()
        .filter_map(|(run, rows)| {
            let dest = image.dest;
            let (x, width) = span(
                run.left,
                run.right - run.left,
                cell.width,
                dest.x,
                dest.width,
            )?;
            let (y, height) = span(run.row, rows, cell.height, dest.y, dest.height)?;
            Some(PixelRect {
                x,
                y,
                width,
                height,
            })
        })
        .collect();
    (!region.is_empty()).then_some(region)
}

#[cfg(all(test, feature = "terminal-images"))]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use base64::Engine as _;

    use crate::host::{
        ImagePlacement, ImagePlane, PixelRect, PixelSize, PresentOutcome, PresentationFrame,
        RecolorTable,
    };
    use crate::prelude::*;
    use crate::{TerminalCellSize, TerminalScreen, TerminalScreenHandle, TestBackend};

    const CELL: PixelSize = PixelSize {
        width: 10,
        height: 20,
    };

    fn rect(x: i32, y: i32, width: u32, height: u32) -> PixelRect {
        PixelRect {
            x,
            y,
            width,
            height,
        }
    }

    /// A pane 8 cells by 4, with whatever the test puts over it.
    #[derive(Clone)]
    struct Pane {
        screen: Rc<RefCell<TerminalScreen>>,
        over: fn() -> Vec<Element>,
    }

    impl Component for Pane {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _: &()) {}

        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, _: &Context<Self>) -> Element {
            let screen = TerminalScreenHandle::new(Rc::clone(&self.screen));
            let mut layers = ZStack::new().child(Terminal::new().border(false).screen(screen));
            for over in (self.over)() {
                layers = layers.child(over);
            }
            layers.into()
        }
    }

    fn pane(output: &str, over: fn() -> Vec<Element>) -> (Pane, TestBackend<Pane>) {
        let mut screen = TerminalScreen::new(4, 8, 0);
        screen.set_cell_size(TerminalCellSize::new(10, 20));
        screen.process_bytes(output.as_bytes());
        let pane = Pane {
            screen: Rc::new(RefCell::new(screen)),
            over,
        };
        let viewport = Rect {
            x: 0,
            y: 0,
            w: 8,
            h: 4,
        };
        let mut backend = TestBackend::new_with_viewport(pane.clone(), viewport);
        backend.render();
        (pane, backend)
    }

    #[cfg(feature = "ui-snapshot-png")]
    #[test]
    fn scaled_terminal_follows_cursor_in_cells_and_presents_the_full_grid_in_pixels() {
        let screen = Rc::new(RefCell::new(TerminalScreen::new(4, 8, 0)));
        screen
            .borrow_mut()
            .process_bytes(b"one\r\ntwo\r\nlast\r\nhere");
        let shared = screen.clone();
        let pane = crate::Mockup::new(move || {
            Terminal::new()
                .screen(shared.clone())
                .scale(0.5)
                .on_resize(Callback::new(|_| panic!("preview resized a program")))
                .on_input(Callback::new(|_| panic!("preview forwarded input")))
                .into()
        });
        let mut backend = TestBackend::new_with_viewport(
            pane,
            Rect {
                x: 0,
                y: 0,
                w: 4,
                h: 2,
            },
        );
        backend.render();
        backend
            .send_key(KeyEvent::new(KeyCode::Char('x'), KeyMods::NONE))
            .unwrap();
        let visible = backend.capture_frame();
        let text: String = visible
            .cells
            .iter()
            .map(|cell| cell.symbol.as_str())
            .collect();
        assert_eq!(text, "lasthere");
        let first = present(&mut backend, |frame| {
            let image = frame.surfaces[0].images.placements()[0];
            assert_eq!(image.dest, rect(0, 0, 40, 40));
            assert_eq!(image.source_rect, rect(0, 0, 64, 64));
            image
        });
        screen.borrow_mut().process_bytes(b"\x1b[Hnext");
        backend.render();
        let next = present(&mut backend, |frame| {
            frame.surfaces[0].images.placements()[0]
        });
        assert_eq!(first.source, next.source);
        assert_ne!(first.revision, next.revision);
    }

    #[cfg(feature = "ui-snapshot-png")]
    #[test]
    fn preview_fits_both_dimensions_and_clears_the_cell_fallback() {
        let screen = Rc::new(RefCell::new(TerminalScreen::new(4, 8, 0)));
        screen.borrow_mut().process_bytes("█margin".as_bytes());
        let pane = crate::Mockup::new(move || {
            Terminal::new()
                .screen(screen.clone())
                .style(
                    Style::new()
                        .bg(Color::Rgb(7, 8, 9))
                        .fg(Color::Rgb(111, 22, 33)),
                )
                .scale(0.5)
                .into()
        });
        let mut backend = TestBackend::new_with_viewport(
            pane,
            Rect {
                x: 0,
                y: 0,
                w: 8,
                h: 1,
            },
        );
        backend.render();
        present(&mut backend, |frame| {
            assert_eq!(text(frame, 0), "        ");
            let images = frame.surfaces[0].images;
            let image = images.placements()[0];
            assert_eq!(image.dest, rect(30, 0, 20, 20));
            let source = images.source(image.source).unwrap();
            let pixels = source.pixels().unwrap();
            assert!(pixels.data().chunks_exact(4).any(|p| p == [7, 8, 9, 255]));
            assert!(
                pixels
                    .data()
                    .chunks_exact(4)
                    .any(|p| p == [111, 22, 33, 255])
            );
        });
    }

    #[cfg(feature = "ui-snapshot-png")]
    #[test]
    fn preview_pixels_follow_density_and_content_but_ignore_cursor_and_modes() {
        let screen = Rc::new(RefCell::new(TerminalScreen::new(4, 8, 0)));
        screen.borrow_mut().process_bytes(b"text");
        let handle = TerminalScreenHandle::new(screen.clone());
        let style = Style::new();
        let (_, initial, picture) = handle.preview(CELL, style).unwrap();
        screen.borrow_mut().process_bytes(b"\x1b[H\x1b[?2004h");
        let (_, current, again) = handle.preview(CELL, style).unwrap();
        assert_eq!(initial, current);
        assert!(std::sync::Arc::ptr_eq(&picture, &again));

        let dense = PixelSize {
            width: 20,
            height: 40,
        };
        let (_, high, sharper) = handle.preview(dense, style).unwrap();
        assert_ne!(high, current);
        assert_eq!((sharper.width(), sharper.height()), (128, 128));
        let (_, recolored, _) = handle
            .preview(dense, style.bg(Color::Rgb(1, 2, 3)))
            .unwrap();
        assert_ne!(recolored, high);
        screen.borrow_mut().process_bytes(b"more");
        assert_ne!(handle.preview(dense, style).unwrap().1, high);
    }

    /// Transmit and place `size` pixels of `rgb`.
    fn image(keys: &str, size: (u32, u32), rgb: [u8; 3]) -> String {
        let pixels = rgb.repeat((size.0 * size.1) as usize);
        let payload = base64::engine::general_purpose::STANDARD.encode(pixels);
        let (s, v) = size;
        format!("\x1b_Ga=T,f=24,q=2,C=1,s={s},v={v},{keys};{payload}\x1b\\")
    }

    fn present<C: Component, R>(
        backend: &mut TestBackend<C>,
        read: impl FnOnce(&PresentationFrame<'_>) -> R,
    ) -> R {
        let mut result = None;
        assert!(backend.present(CELL, |frame| {
            for cell in frame.surfaces[0].cells.rows().flatten() {
                assert!(
                    !cell.symbol().contains('\u{fdd1}'),
                    "a mark was left behind"
                );
            }
            result = Some(read(frame));
            PresentOutcome::Presented
        }));
        result.expect("a frame was shown")
    }

    fn text(frame: &PresentationFrame<'_>, row: u16) -> String {
        let cells = frame.surfaces[0].cells.row(row);
        cells.map(|cell| cell.symbol()).collect()
    }

    #[test]
    fn a_pane_s_images_keep_their_pixels_place_and_the_text_around_them() {
        let output = format!(
            "\x1b[2;1Hlong text\x1b[2;3H{}\x1b[1;1H{}",
            image("i=1,X=3,Y=5,z=-1", (17, 23), [9, 8, 7]),
            image("i=2,z=4", (10, 20), [1, 2, 3]),
        );
        let (_, mut backend) = pane(&output, Vec::new);
        present(&mut backend, |frame| {
            let images = frame.surfaces[0].images;
            let placed: Vec<_> = images
                .placements()
                .iter()
                .map(|image| (image.plane, image.z, image.dest, image.source_rect))
                .collect();
            assert_eq!(
                placed,
                [
                    (
                        ImagePlane::BelowText,
                        -1,
                        rect(23, 25, 17, 23),
                        rect(0, 0, 17, 23)
                    ),
                    (
                        ImagePlane::AboveText,
                        4,
                        rect(0, 0, 10, 20),
                        rect(0, 0, 10, 20)
                    ),
                ]
            );
            let below = &images.placements()[0];
            assert_eq!(images.region(below.visible), [rect(23, 25, 17, 23)]);
            let source = images.source(below.source).unwrap();
            let pixels = source.pixels().unwrap();
            assert_eq!((pixels.width(), pixels.height()), (17, 23));
            assert_eq!(&pixels.data()[..4], [9, 8, 7, 255]);
            assert_eq!(text(frame, 1), "long tex");
        });
    }

    #[test]
    fn what_is_painted_over_an_image_hides_it_there() {
        let (_, mut backend) = pane(&image("i=1,z=1", (80, 80), [1, 2, 3]), || {
            vec![
                Text::new("X")
                    .width(Length::Px(1))
                    .height(Length::Px(1))
                    .into(),
            ]
        });
        present(&mut backend, |frame| {
            let images = frame.surfaces[0].images;
            assert_eq!(images.placements().len(), 1);
            let region = images.region(images.placements()[0].visible);
            let shown: u32 = region.iter().map(|rect| rect.width * rect.height).sum();
            assert_eq!(shown, 80 * 80 - 10 * 20, "{region:?}");
            let x = frame.surfaces[0].cells.rows().flatten();
            assert_eq!(x.filter(|cell| cell.symbol() == "X").count(), 1);
        });
    }

    #[test]
    fn new_pixels_are_a_change_of_the_image_alone() {
        let (pane, mut backend) = pane(&image("i=1,p=1", (10, 20), [1, 2, 3]), Vec::new);
        let first = present(&mut backend, |frame| {
            frame.surfaces[0].images.placements()[0]
        });
        assert!(!backend.present(CELL, |_| unreachable!("the host shows everything")));

        let next = image("i=1,p=1", (10, 20), [4, 5, 6]);
        pane.screen
            .borrow_mut()
            .process_bytes(format!("\x1b[H{next}").as_bytes());
        backend.refresh_live_terminals();
        let check = |frame: &PresentationFrame<'_>| {
            let surface = &frame.surfaces[0];
            assert!(surface.images_changed);
            let next = surface.images.placements()[0];
            assert_eq!((next.source, next.dest), (first.source, first.dest));
            assert_ne!(next.revision, first.revision);
            let source = surface.images.source(next.source).unwrap();
            let pixels = source.pixels().unwrap();
            assert_eq!(&pixels.data()[..4], [4, 5, 6, 255]);
            assert_eq!(surface.damage, crate::host::Damage::Rows(&[]));
        };
        // Until it shows, it is part of the next frame.
        assert!(backend.present(CELL, |frame| {
            check(frame);
            PresentOutcome::NotPresented
        }));
        present(&mut backend, check);
        assert!(!backend.present(CELL, |_| unreachable!("the host shows everything")));

        // A host that lost what it had needs the images again, whatever the frame changed.
        pane.screen.borrow_mut().process_bytes(b"\x1b[4;1Hx");
        backend.refresh_live_terminals();
        assert!(backend.present(CELL, |frame| {
            assert!(!frame.surfaces[0].images_changed);
            PresentOutcome::Lost
        }));
        present(&mut backend, |frame| {
            assert!(frame.surfaces[0].images_changed);
            assert_eq!(frame.surfaces[0].damage, crate::host::Damage::Full);
        });
    }

    thread_local! {
        static DIMMED: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    }

    /// Two rows of cells that dim what is under them, while [`DIMMED`] holds.
    fn dimmed_rows() -> Vec<Element> {
        if !DIMMED.get() {
            return Vec::new();
        }
        vec![
            VStack::new()
                .child(
                    Canvas::new()
                        .style(Style::new().dim_by(0.5))
                        .height(Length::Px(2)),
                )
                .child(Spacer::new())
                .into(),
        ]
    }

    #[test]
    fn a_backdrop_recolors_the_image_under_it_and_leaves_its_pixels() {
        DIMMED.set(false);
        let (_, mut backend) = pane(&image("i=1,z=1", (80, 80), [200, 100, 50]), dimmed_rows);
        let plain = present(&mut backend, |frame| {
            let placement = frame.surfaces[0].images.placements()[0];
            assert_eq!(placement.recolored, None);
            placement
        });

        DIMMED.set(true);
        backend.render();
        present(&mut backend, |frame| {
            let images = frame.surfaces[0].images;
            let placement = images.placements()[0];
            // The host keeps what it made of the pixels.
            assert_eq!(
                (placement.source, placement.revision),
                (plain.source, plain.revision)
            );
            let areas = images.recoloring(placement.recolored.expect("recolored"));
            assert_eq!(areas.len(), 1);
            assert_eq!(areas[0].rect, rect(0, 0, 80, 40), "two rows of cells");
            let recolor = images.recolor(areas[0].recolor).expect("its table");
            let RecolorTable::Channels(channels) = recolor.table() else {
                panic!("dimming works channel by channel");
            };
            let [r, g, b] = channels;
            assert_eq!((r[200], g[100], b[50]), (100, 50, 25));
            let source = images.source(placement.source).unwrap();
            assert_eq!(&source.pixels().unwrap().data()[..4], [200, 100, 50, 255]);
        });
        DIMMED.set(true);
    }

    #[test]
    fn a_pane_s_new_picture_under_a_backdrop_is_recolored_without_a_paint() {
        DIMMED.set(true);
        let (pane, mut backend) = pane(&image("i=1,p=1", (80, 80), [1, 2, 3]), dimmed_rows);
        let first = present(&mut backend, |frame| {
            frame.surfaces[0].images.placements()[0]
        });
        assert!(first.recolored.is_some());

        let next = image("i=1,p=1", (80, 80), [4, 5, 6]);
        pane.screen
            .borrow_mut()
            .process_bytes(format!("\x1b[H{next}").as_bytes());
        backend.refresh_live_terminals();
        present(&mut backend, |frame| {
            let surface = &frame.surfaces[0];
            assert_eq!(surface.damage, crate::host::Damage::Rows(&[]));
            let next = surface.images.placements()[0];
            assert_ne!(next.revision, first.revision);
            let recolored = |placement: ImagePlacement| {
                surface.images.recoloring(placement.recolored.unwrap())[0].rect
            };
            assert_eq!(recolored(next), rect(0, 0, 80, 40));
        });
    }

    /// Layers that mix channels recolor through a cube.
    #[test]
    fn an_elevating_backdrop_recolors_through_a_cube() {
        let (_, mut backend) = pane(&image("i=1,z=1", (80, 80), [1, 2, 3]), || {
            vec![Canvas::new().style(Style::new().elevate_by(0.5)).into()]
        });
        present(&mut backend, |frame| {
            let images = frame.surfaces[0].images;
            let placement = images.placements()[0];
            let areas = images.recoloring(placement.recolored.expect("recolored"));
            assert_eq!(areas.len(), 1);
            assert_eq!(areas[0].rect, rect(0, 0, 80, 80));
            let recolor = images.recolor(areas[0].recolor).expect("its table");
            let RecolorTable::Cube(cube) = recolor.table() else {
                panic!("elevating mixes channels");
            };
            let levels = RecolorTable::CUBE_LEVELS;
            assert_eq!(cube.len(), levels.pow(3));
            // Levels 10, 20 and 30, at their middles.
            let (r, g, b) = Color::Rgb(42, 82, 122).elevate_by(0.5).to_rgb().unwrap();
            assert_eq!(cube[(10 * levels + 20) * levels + 30], [r, g, b]);
        });
    }

    #[derive(Clone)]
    struct Pictures;

    impl Component for Pictures {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _: &()) {}

        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, _: &Context<Self>) -> Element {
            let mut bytes = std::io::Cursor::new(Vec::new());
            image::RgbaImage::from_pixel(40, 20, image::Rgba([1, 2, 3, 128]))
                .write_to(&mut bytes, image::ImageFormat::Png)
                .unwrap();
            let bytes: std::sync::Arc<[u8]> = bytes.into_inner().into();
            let picture = |fit, width| {
                Image::from_bytes(std::sync::Arc::clone(&bytes))
                    .fit(fit)
                    .width(Length::Px(width))
                    .height(Length::Px(2))
            };
            VStack::new()
                .child(picture(ImageFit::Scale, 8))
                .child(picture(ImageFit::Cover, 4))
                .child(picture(ImageFit::Crop, 8))
                .into()
        }
    }

    #[test]
    fn image_widgets_fit_their_pictures() {
        let viewport = Rect {
            x: 0,
            y: 0,
            w: 8,
            h: 6,
        };
        let mut backend = TestBackend::new_with_viewport(Pictures, viewport);
        backend.render();
        present(&mut backend, |frame| {
            let images = frame.surfaces[0].images;
            let placed: Vec<_> = images
                .placements()
                .iter()
                .map(|image| (image.source_rect, image.dest))
                .collect();
            assert_eq!(
                placed,
                [
                    (rect(0, 0, 40, 20), rect(0, 0, 80, 40)),
                    (rect(10, 0, 20, 20), rect(0, 40, 40, 40)),
                    (rect(0, 0, 40, 20), rect(0, 80, 40, 20)),
                ]
            );
            let sources: std::collections::HashSet<_> = images
                .placements()
                .iter()
                .map(|image| image.source)
                .collect();
            assert_eq!(sources.len(), 1, "one picture is one image");
            let source = images.source(images.placements()[0].source).unwrap();
            let pixels = source.pixels().unwrap();
            assert_eq!(&pixels.data()[..4], [1, 2, 3, 128]);
        });
    }

    #[test]
    fn an_image_that_comes_back_keeps_its_name() {
        let png = |shade: u8| -> std::sync::Arc<[u8]> {
            let mut png = std::io::Cursor::new(Vec::new());
            image::RgbaImage::from_pixel(10, 20, image::Rgba([shade, 2, 3, 255]))
                .write_to(&mut png, image::ImageFormat::Png)
                .expect("png");
            png.into_inner().into()
        };
        let (first, second) = (png(1), png(2));
        let showing = Rc::new(std::cell::Cell::new(0_u8));
        let which = Rc::clone(&showing);
        let mut backend = TestBackend::new_with_viewport(
            crate::Mockup::new(move || {
                let bytes = if which.get() == 0 { &first } else { &second };
                Image::from_bytes(std::sync::Arc::clone(bytes)).into()
            }),
            Rect {
                x: 0,
                y: 0,
                w: 4,
                h: 2,
            },
        );
        let mut shown = |picture: u8| {
            showing.set(picture);
            backend.render();
            present(&mut backend, |frame| {
                frame.surfaces[0].images.placements()[0].source
            })
        };
        let key = shown(0);
        assert_ne!(shown(1), key);
        assert_eq!(shown(0), key);
    }

    #[test]
    fn an_image_is_laid_out_on_the_host_s_cells_whatever_their_size() {
        let bytes: std::sync::Arc<[u8]> = {
            let mut png = std::io::Cursor::new(Vec::new());
            image::RgbaImage::from_pixel(40, 40, image::Rgba([1, 2, 3, 255]))
                .write_to(&mut png, image::ImageFormat::Png)
                .expect("png");
            png.into_inner().into()
        };
        let mut backend = TestBackend::new_with_viewport(
            crate::Mockup::new(move || {
                VStack::new()
                    .child(Image::from_bytes(std::sync::Arc::clone(&bytes)))
                    .child(Text::new("below"))
                    .into()
            }),
            Rect {
                x: 0,
                y: 0,
                w: 20,
                h: 10,
            },
        );
        backend.render();
        for (cell, rows) in [((10, 20), 2), ((10, 10), 4), ((20, 40), 1)] {
            let cell = PixelSize {
                width: cell.0,
                height: cell.1,
            };
            let mut shown = None;
            backend.present(cell, |frame| {
                let image = frame.surfaces[0].images.placements()[0].dest;
                let below = (0..10).find(|&row| text(frame, row).starts_with("below"));
                shown = Some((image, below));
                PresentOutcome::Presented
            });
            assert_eq!(shown, Some((rect(0, 0, 40, 40), Some(rows))), "{cell:?}");
        }
    }
}
