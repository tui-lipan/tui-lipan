//! Rebuild UI-thread image sources and splice a snapshot into a desktop frame.
use super::{
    Arc, BackdropChannels, BackdropTransform, Buffer, Caret, Color, CursorShape, Geometry,
    ImagePlane, PaneFrame, Picture, PixelPoint, PixelRect, PixelSize, Table, to_cell_color,
};
use crate::{
    host::{
        CellGrid, Cursor, Damage, ImagePixels, ImagePlacement, ImageRevision, ImageScene,
        ImageSourceKey, RecolorArea, RecolorKey, RecolorTable, RecolorTables, RecoloringId,
        RegionId, SceneData, SourcePixels, Surface, SurfaceId,
    },
    render::{common::apply_color_transforms_to_cell, style::Color as CellColor},
    style::ColorTransform,
};
use std::{cell::Cell, rc::Rc};

#[derive(Clone, Debug)]
pub(crate) struct PreparedPane {
    layers: Vec<PreparedLayer>,
    cursor: Option<Caret>,
    cell: PixelSize,
}

#[derive(Clone, Debug)]
struct PreparedLayer {
    primitives: Vec<crate::host::NativePrimitive>,
    paragraphs: Vec<crate::host::NativeParagraph>,
    info: Geometry,
    cells: Arc<Buffer>,
    images: SceneData,
}

struct Pixels {
    width: u32,
    height: u32,
    data: Arc<[u8]>,
}

impl SourcePixels for Pixels {
    fn pixels(&self) -> Option<ImagePixels<'_>> {
        ImagePixels::new(self.width, self.height, self.width as usize * 4, &self.data)
    }
}

impl RecolorTables for Table {
    fn table(&self) -> RecolorTable<'_> {
        match self {
            Table::Channels(rgb) => RecolorTable::Channels(rgb),
            Table::Cube(colors) => RecolorTable::Cube(colors),
        }
    }
}

// Pixel measures in a child frame use its own cell metrics. Round both
// endpoints together so adjacent image regions still share an edge.
struct Scale {
    x: f64,
    y: f64,
}

impl Scale {
    fn point(&self, point: PixelPoint) -> PixelPoint {
        PixelPoint {
            x: (f64::from(point.x) * self.x).round() as i32,
            y: (f64::from(point.y) * self.y).round() as i32,
        }
    }
    fn rect(&self, r: PixelRect) -> PixelRect {
        let start = self.point(PixelPoint { x: r.x, y: r.y });
        let end = self.point(PixelPoint {
            x: r.x.saturating_add_unsigned(r.width),
            y: r.y.saturating_add_unsigned(r.height),
        });
        PixelRect {
            x: start.x,
            y: start.y,
            width: start.x.abs_diff(end.x),
            height: start.y.abs_diff(end.y),
        }
    }
    fn geometry(&self, mut g: Geometry) -> Geometry {
        g.origin = self.point(g.origin);
        g.input_origin = g.input_origin.map(|point| self.point(point));
        g.clip = self.rect(g.clip);
        g.shadow_clip = g.shadow_clip.map(|r| self.rect(r));
        g.chrome_box = g.chrome_box.map(|r| self.rect(r));
        let scale = self.x.min(self.y) as f32;
        g.corner_radius *= scale;
        if let Some(shadow) = &mut g.shadow {
            shadow.offset_x *= self.x as f32;
            shadow.offset_y *= self.y as f32;
            shadow.blur *= scale;
            shadow.spread *= scale;
        }
        g
    }
    fn scene(&self, images: &[Picture], tables: &[Table]) -> SceneData {
        // Host image keys start at zero. Never accept keys from another
        // process, or its uploads could replace another pane's texture.
        thread_local! {
            static NEXT_IMAGE: Cell<u64> = const { Cell::new(1 << 63) };
            static NEXT_RECOLOR: Cell<u64> = const { Cell::new(1 << 63) };
        }
        let mut scene = SceneData::default();
        for table in tables {
            let key = RecolorKey(NEXT_RECOLOR.with(|next| next.replace(next.get() + 1)));
            scene.recolors.push((key, Rc::new(table.clone())));
        }
        for image in images {
            let p = &image.placement;
            let source = ImageSourceKey::new(NEXT_IMAGE.with(|next| next.replace(next.get() + 1)));
            let visible = RegionId(scene.regions.len() as u32);
            let dest = self.rect(p.dest);
            let regions = p
                .regions
                .iter()
                .map(|r| intersection(dest, self.rect(*r)))
                .filter(|r| r.width > 0 && r.height > 0)
                .collect::<Vec<_>>();
            if regions.is_empty() {
                continue;
            }
            let recolored = (!p.recolors.is_empty()).then(|| {
                let id = RecoloringId(scene.recolorings.len() as u32);
                let areas = p
                    .recolors
                    .iter()
                    .map(|&(r, index)| RecolorArea {
                        rect: intersection(dest, self.rect(r)),
                        recolor: scene.recolors[usize::from(index)].0,
                    })
                    .filter(|a| a.rect.width != 0 && a.rect.height != 0)
                    .collect();
                scene.recolorings.push(areas);
                id
            });
            scene.sources.push((
                source,
                Rc::new(Pixels {
                    width: p.width,
                    height: p.height,
                    data: Arc::clone(&image.rgba),
                }),
            ));
            scene.regions.push(regions);
            scene.placements.push(ImagePlacement {
                source,
                revision: ImageRevision::new(0),
                source_rect: p.source,
                dest,
                visible,
                plane: if p.above_text {
                    ImagePlane::AboveText
                } else {
                    ImagePlane::BelowText
                },
                z: p.z,
                recolored,
            });
        }
        scene
    }
}

fn intersection(a: PixelRect, b: PixelRect) -> PixelRect {
    let x = a.x.max(b.x);
    let y = a.y.max(b.y);
    let right =
        a.x.saturating_add_unsigned(a.width)
            .min(b.x.saturating_add_unsigned(b.width));
    let bottom =
        a.y.saturating_add_unsigned(a.height)
            .min(b.y.saturating_add_unsigned(b.height));
    PixelRect {
        x,
        y,
        width: right.saturating_sub(x).max(0) as u32,
        height: bottom.saturating_sub(y).max(0) as u32,
    }
}

impl PaneFrame {
    pub(crate) fn prepare(&self, cell: PixelSize, host: &[ColorTransform]) -> PreparedPane {
        let scale = Scale {
            x: f64::from(cell.width) / f64::from(self.header.cell.width),
            y: f64::from(cell.height) / f64::from(self.header.cell.height),
        };
        let background = self.header.background.map(to_cell_color);
        let mut layers = Vec::new();
        for (i, layer) in self.layers.iter().enumerate() {
            let mut cells = Arc::clone(&layer.cells);
            let mut info = scale.geometry(layer.info);
            let mut primitives = layer.primitives.clone();
            for item in &mut primitives {
                item.scale(scale.x as f32, scale.y as f32);
            }
            if let Some(bg) = self.header.background
                && info.glass.is_none_or(|glass| glass.cells != Color::Reset)
            {
                // A reset background belongs to the child app. Resolve it
                // before applying child backdrops and host focus effects.
                for item in &mut primitives {
                    item.resolve_background(bg);
                }
                let bg = to_cell_color(bg);
                for cell in Arc::make_mut(&mut cells).as_mut_slice() {
                    if cell.bg == CellColor::Reset && !cell.transparent {
                        cell.bg = bg;
                    }
                }
            }
            // A desktop backdrop is frame-wide. Resolve child effects here,
            // so opening a modal cannot tint adjacent panes or host chrome.
            let effects = self.layers[i + 1..].iter().filter_map(|overlay| {
                let transform = match overlay.info.backdrop? {
                    BackdropTransform::Dim(a) => ColorTransform::dim(a),
                    BackdropTransform::Tint { color, amount } => {
                        ColorTransform::tint(color, amount)
                    }
                };
                let fg =
                    (overlay.info.backdrop_channels == BackdropChannels::All).then_some(transform);
                Some((transform, fg))
            });
            for (transform, fg) in effects.chain(host.iter().copied().map(|t| (t, Some(t)))) {
                for cell in Arc::make_mut(&mut cells).as_mut_slice() {
                    apply_color_transforms_to_cell(cell, fg, Some(transform), background);
                }
                for item in &mut primitives {
                    item.transform(transform, fg.is_some());
                }
                if let Some(glass) = &mut info.glass {
                    glass.cells = transform.apply(glass.cells);
                    glass.color = transform.apply(glass.color);
                }
            }
            let paragraphs = layer
                .paragraphs
                .iter()
                .filter_map(|p| {
                    let start = usize::from(p.first);
                    let range = start..start + p.breaks.len();
                    let lines = primitives.get(range.clone())?;
                    let crate::host::NativePrimitive::Text { rect, .. } = lines.first()? else {
                        return None;
                    };
                    let area = crate::host::NativeRect::new(
                        rect.x,
                        rect.y,
                        f32::from(p.columns) * cell.width as f32,
                        p.breaks.len() as f32 * cell.height as f32,
                    );
                    let spaces = " ".repeat(usize::from(p.breaks.iter().map(|b| b.0).max()?));
                    let gaps = p
                        .breaks
                        .iter()
                        .map(|&(gap, tail)| Some((&spaces[..usize::from(gap)], usize::from(tail))));
                    crate::host::NativeParagraph::from_rows(
                        range,
                        lines,
                        gaps,
                        area,
                        CellGrid::new(&cells),
                        cell,
                    )
                })
                .collect();
            layers.push(PreparedLayer {
                paragraphs,
                primitives,
                info,
                cells,
                images: scale.scene(&layer.images, &layer.tables),
            });
        }
        PreparedPane {
            layers,
            cursor: self.header.cursor,
            cell,
        }
    }
}

// Reserve the high half of the id space for child surfaces. Only the
// embedding host assigns namespaces, and each placement has its own.
const MAX_NAMESPACE: u64 = 1 << 55;
fn id(namespace: u64, layer: u8) -> SurfaceId {
    SurfaceId::new((1 << 63) | (namespace << 8) | u64::from(layer))
}

impl PreparedPane {
    pub(crate) fn surfaces(
        &self,
        origin: PixelPoint,
        clip: PixelRect,
        cell: PixelSize,
        namespace: u64,
    ) -> Vec<Surface<'_>> {
        if namespace >= MAX_NAMESPACE
            || cell != self.cell
            || !(1..=PaneFrame::MAX_CELL).contains(&cell.width)
            || !(1..=PaneFrame::MAX_CELL).contains(&cell.height)
        {
            return Vec::new();
        }
        let translate = |rect: PixelRect| PixelRect {
            x: rect.x.saturating_add(origin.x),
            y: rect.y.saturating_add(origin.y),
            ..rect
        };
        self.layers
            .iter()
            .enumerate()
            .map(|(i, layer)| {
                let g = layer.info;
                let mut s = Surface::whole(
                    CellGrid::new(&layer.cells),
                    Damage::Full,
                    ImageScene::new(&layer.images),
                    true,
                    cell,
                );
                s.primitives = &layer.primitives;
                s.id = id(namespace, i as u8);
                let place = |p: PixelPoint| PixelPoint {
                    x: origin.x.saturating_add(p.x),
                    y: origin.y.saturating_add(p.y),
                };
                s.origin = place(g.origin);
                s.pane_input_origin = g.input_origin.map(place);
                let child_clip = translate(g.clip);
                s.clip = intersection(clip, child_clip);
                // Reflow must never bring a hidden row into view. Its hit
                // would land outside the pane when mapped to the source cell.
                if s.clip == child_clip {
                    s.paragraphs = &layer.paragraphs;
                }
                s.opacity = g.opacity;
                s.corner_radius = g.corner_radius;
                s.shadow = g.shadow;
                s.shadow_clip = Some(
                    g.shadow_clip
                        .map_or(clip, |r| intersection(clip, translate(r))),
                );
                s.chrome_box = g.chrome_box.map(translate);
                s.glass = g.glass;
                s
            })
            .collect()
    }

    pub(crate) fn cursor(&self, namespace: u64) -> Option<Cursor> {
        if namespace >= MAX_NAMESPACE {
            return None;
        }
        let c = self.cursor?;
        Some(Cursor {
            surface: id(namespace, c.layer),
            column: c.column,
            row: c.row,
            color: c.color,
            blinking: c.blinking,
            shape: match c.shape {
                1 => Some(CursorShape::Block),
                2 => Some(CursorShape::HollowBlock),
                3 => Some(CursorShape::Underline),
                4 => Some(CursorShape::Bar),
                _ => None,
            },
        })
    }
}
