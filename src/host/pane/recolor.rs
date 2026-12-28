//! Preserve the image masks of a flattened overlay as well as the backdrop
//! of an independent surface. Both must stay inside the child application.
use super::{Arc, BackdropTransform, Budget, Color, MAX_REGIONS, PixelRect, Surface, rect_ok};
use crate::host::{ImagePlacement, ImageScene, RecolorKey, RecolorTable};
use std::collections::HashMap;

type Channels = [[u8; 256]; 3];
const CUBE_LEN: usize = RecolorTable::CUBE_LEVELS.pow(3);
const MAX_TABLE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone)]
pub(super) enum Table {
    Channels(Arc<Channels>),
    Cube(Arc<[[u8; 3]]>),
}

impl Budget {
    pub(super) fn table(&mut self, cube: bool) -> Option<usize> {
        let len = if cube { CUBE_LEN * 3 } else { 768 };
        self.table_bytes += len;
        (self.table_bytes <= MAX_TABLE_BYTES).then_some(len)
    }
}

#[derive(Default)]
pub(super) struct Tables {
    pub(super) tables: Vec<Table>,
    indices: HashMap<RecolorKey, u16>,
    backdrop: Option<Arc<Channels>>,
}

impl Tables {
    pub(super) fn new(above: &[Surface<'_>]) -> Self {
        if !above.iter().any(|s| s.backdrop.is_some()) {
            return Self::default();
        }
        let mut channels = [[0; 256]; 3];
        for v in 0..=u8::MAX {
            let color =
                above
                    .iter()
                    .filter_map(|s| s.backdrop)
                    .fold(Color::Rgb(v, v, v), |c, b| match b {
                        BackdropTransform::Dim(a) => c.dim_by(a),
                        BackdropTransform::Tint { color, amount } => c.blend_toward(color, amount),
                    });
            if let Color::Rgb(r, g, b) = color {
                let i = usize::from(v);
                channels[0][i] = r;
                channels[1][i] = g;
                channels[2][i] = b;
            }
        }
        Self {
            backdrop: Some(Arc::new(channels)),
            ..Self::default()
        }
    }

    fn register(
        &mut self,
        scene: ImageScene<'_>,
        key: RecolorKey,
        budget: &mut Budget,
    ) -> Option<u16> {
        if let Some(&index) = self.indices.get(&key) {
            return Some(index);
        }
        let recolor = scene.recolor(key)?;
        let table = match recolor.table() {
            RecolorTable::Channels(rgb) => {
                budget.table(false)?;
                let mut rgb = *rgb;
                if let Some(bg) = &self.backdrop {
                    for (channel, lut) in rgb.iter_mut().zip(bg.iter()) {
                        for value in channel {
                            *value = lut[usize::from(*value)];
                        }
                    }
                }
                Table::Channels(Arc::new(rgb))
            }
            RecolorTable::Cube(colors) => {
                budget.table(true)?;
                if colors.len() != CUBE_LEN {
                    return None;
                }
                let mut colors: Arc<[[u8; 3]]> = colors.into();
                if let Some(bg) = &self.backdrop {
                    for color in Arc::make_mut(&mut colors) {
                        for (value, lut) in color.iter_mut().zip(bg.iter()) {
                            *value = lut[usize::from(*value)];
                        }
                    }
                }
                Table::Cube(colors)
            }
        };
        let index = u16::try_from(self.tables.len()).ok()?;
        self.tables.push(table);
        self.indices.insert(key, index);
        Some(index)
    }

    pub(super) fn areas(
        &mut self,
        scene: ImageScene<'_>,
        p: &ImagePlacement,
        budget: &mut Budget,
    ) -> Option<Vec<(PixelRect, u16)>> {
        let mut plain = Vec::new();
        if let Some(bg) = &self.backdrop {
            if self.tables.is_empty() {
                budget.table(false)?;
                self.tables.push(Table::Channels(Arc::clone(bg)));
            }
            plain.push(p.dest);
        }
        let mut areas = Vec::new();
        for area in p.recolored.map_or(&[][..], |id| scene.recoloring(id)) {
            if areas.len() >= MAX_REGIONS || !rect_ok(area.rect) {
                return None;
            }
            let key = self.register(scene, area.recolor, budget)?;
            areas.push((area.rect, key));
            if !plain.is_empty() {
                let mut rest = Vec::new();
                for rect in plain {
                    exclude(rect, area.rect, &mut rest);
                }
                if rest.len() > MAX_REGIONS {
                    return None;
                }
                plain = rest;
            }
        }
        // Table zero covers only the parts that had no more specific
        // recolor. Applying it over another area would tint it twice.
        areas.extend(plain.into_iter().map(|rect| (rect, 0)));
        Some(areas)
    }
}

fn exclude(base: PixelRect, hole: PixelRect, out: &mut Vec<PixelRect>) {
    let (x, y) = (base.x, base.y);
    let (r, b) = (
        x.saturating_add_unsigned(base.width),
        y.saturating_add_unsigned(base.height),
    );
    let (x0, y0) = (x.max(hole.x), y.max(hole.y));
    let x1 = r.min(hole.x.saturating_add_unsigned(hole.width));
    let y1 = b.min(hole.y.saturating_add_unsigned(hole.height));
    if x0 >= x1 || y0 >= y1 {
        out.push(base);
        return;
    }
    for (x, y, r, b) in [
        (x, y, r, y0),
        (x, y1, r, b),
        (x, y0, x0, y1),
        (x1, y0, r, y1),
    ] {
        if x < r && y < b {
            out.push(PixelRect {
                x,
                y,
                width: x.abs_diff(r),
                height: y.abs_diff(b),
            });
        }
    }
}
