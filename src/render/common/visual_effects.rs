use crate::render::buffer::{Buffer, Cell};
use crate::render::layout::Rect as RRect;
use crate::render::style::{Color as RColor, Modifier as RMod};

use crate::app::ContrastPolicy;
use crate::style::{
    Color, ColorTransform, EffectAxis, EffectCell, EffectChannels, EffectContext, EffectPalette,
    EffectPrepareContext, Rect, RetroPreset, Style, VisualEffect,
};
use crate::utils::color_contrast::{
    readable_text_color, readable_text_color_apca, readable_text_color_black_or_white,
};

use super::cells::BufferSnapshot;
use super::colors::{from_cell_color, to_cell_color};
use super::convert::to_buffer_rect;
use super::style_resolve::{resolve_host_palette_cell, resolve_host_palette_color};

pub(crate) fn dim_cell_color(color: RColor, amount: f32) -> RColor {
    if color == RColor::Reset {
        return RColor::Reset;
    }
    let our = from_cell_color(color);

    match our.dim_by(amount) {
        Color::Rgb(r, g, b) => RColor::Rgb(r, g, b),
        _ => color,
    }
}

/// [`dim_cell_color`] that respects the terminal palette: a palette color dims from the RGB
/// the host reported for it when that is known, and otherwise stays on-palette.
///
/// Returns the resolved color and whether the cell should gain the `DIM` modifier; see
/// [`preserve_palette_blend`].
fn dim_cell_color_on_palette(color: RColor, amount: f32) -> (RColor, bool) {
    let source = resolve_host_palette_cell(color);
    keep_palette_color(source, dim_cell_color(source, amount))
}

/// [`tint_cell_color`] that respects the terminal palette: palette colors, the tint included,
/// blend from the RGB the host reported for them when that is known, and otherwise the source
/// stays on-palette.
///
/// Returns the resolved color and whether the cell should gain the `DIM` modifier; see
/// [`preserve_palette_blend`].
pub(crate) fn tint_cell_color_on_palette(color: RColor, tint: Color, alpha: f32) -> (RColor, bool) {
    let source = resolve_host_palette_cell(color);
    let tint = resolve_host_palette_color(tint);
    keep_palette_color(source, tint_cell_color(source, tint, alpha))
}

fn keep_palette_color(source: RColor, result: RColor) -> (RColor, bool) {
    match preserve_palette_blend(from_cell_color(source), from_cell_color(result)) {
        Some(darkened) => (source, darkened),
        None => (result, false),
    }
}

/// Apply `transform` to a cell color while preserving terminal-palette fidelity.
///
/// Named/indexed ("palette") colors carry no fixed RGB: the terminal resolves them against
/// the user's configured 16/256-color palette. Blending such a color (opacity, tint, dim)
/// forces it to its *standard* ANSI RGB and emits truecolor, which bypasses any remapped
/// palette and visibly shifts the hue — e.g. a palette whose bright-cyan is remapped to a
/// pink would suddenly render literal cyan as a pane fades behind a modal backdrop. When a
/// transform would push a palette color into truecolor, keep the palette color and report
/// whether it darkened, so the caller can express the de-emphasis with the terminal's own
/// `DIM` attribute instead. Truecolor inputs blend exactly as before. When the host palette
/// is known, palette colors resolve to the RGB the host reported and blend exactly too.
///
/// Returns the resolved color and whether the cell should gain the `DIM` modifier.
fn transform_cell_color(
    color: RColor,
    transform: ColorTransform,
    backdrop: Option<RColor>,
    preserve_reset: bool,
) -> (RColor, bool) {
    if preserve_reset && color == RColor::Reset {
        return (color, false);
    }

    let source = resolve_host_palette_color(from_cell_color(color));
    let backdrop = backdrop.map(|backdrop| resolve_host_palette_color(from_cell_color(backdrop)));
    let transform = transform.map_colors(resolve_host_palette_color);
    let result = transform.apply_with_backdrop(source, backdrop);
    if let Some(darkened) = preserve_palette_blend(source, result) {
        return (color, darkened);
    }

    (to_cell_color(result), false)
}

/// Decide whether a blend/transform that produced `result` from `source` should keep the
/// original palette color instead of emitting `result` as truecolor.
///
/// Named/indexed ("palette") colors have no fixed RGB — the terminal resolves them against
/// the user's configured palette. Any blend (opacity, tint, dim, compositing) forces them to
/// their *standard* ANSI RGB, which bypasses a remapped palette and shifts the hue (e.g. a
/// remapped bright-cyan rendering as literal cyan). Only the hue is at risk, and only a
/// *chromatic* result carries hue: a grayscale/near-black result (white/gray dimming, full-dim
/// spotlight masks) has nothing to corrupt and should darken normally.
///
/// Returns `Some(darkened)` to keep the palette `source` on-palette — the caller should add the
/// terminal's `DIM` attribute when `darkened` is true — or `None` to emit the truecolor `result`.
pub(crate) fn preserve_palette_blend(source: Color, result: Color) -> Option<bool> {
    if matches!(source, Color::Rgb(..)) || source.to_rgb().is_none() {
        return None;
    }
    let Color::Rgb(r, g, b) = result else {
        return None;
    };
    let chroma = r.max(g).max(b) - r.min(g).min(b);
    (chroma > PALETTE_HUE_CHROMA_THRESHOLD).then(|| result.luminance() < source.luminance())
}

/// Minimum RGB chroma (max channel − min channel, 0–255) for a blended palette color to be
/// treated as still carrying a hue worth preserving. Below this the result is effectively
/// grayscale and safe to emit as truecolor.
const PALETTE_HUE_CHROMA_THRESHOLD: u8 = 24;

fn dedupe_effect_transform(
    transform: Option<ColorTransform>,
    dim_amount: Option<f32>,
    tint: Option<(Color, f32)>,
) -> Option<ColorTransform> {
    let transform = transform?;

    // Only a fixed amount can duplicate the style's own fixed `dim_amount` / `tint` hooks.
    match transform {
        ColorTransform::Dim(amount)
            if dim_amount
                .is_some_and(|dim| Some(dim.to_bits()) == amount.as_fixed().map(f32::to_bits)) =>
        {
            None
        }
        ColorTransform::Tint(color, alpha)
            if tint.is_some_and(|(tint_color, tint_alpha)| {
                tint_color == color
                    && Some(tint_alpha.to_bits()) == alpha.as_fixed().map(f32::to_bits)
            }) =>
        {
            None
        }
        _ => Some(transform),
    }
}

fn apply_dim_amount_to_cell(cell: &mut Cell, amount: f32, terminal_bg: Option<RColor>) {
    let skip_fg_dim = terminal_bg.is_some_and(|tbg| cell.bg == RColor::Reset && cell.fg == tbg);
    let (new_fg, fg_dim) = if skip_fg_dim {
        (cell.fg, false)
    } else {
        dim_cell_color_on_palette(cell.fg, amount)
    };
    let (new_bg, bg_dim) = dim_cell_color_on_palette(cell.bg, amount);

    if new_fg != RColor::Reset {
        cell.fg = new_fg;
    }
    if new_bg != RColor::Reset {
        cell.bg = new_bg;
    }

    if fg_dim || bg_dim || (amount > 0.0 && new_fg == RColor::Reset && new_bg == RColor::Reset) {
        cell.modifier.insert(RMod::DIM);
    }
}

fn apply_contrast_policy_to_cell(cell: &mut Cell, policy: ContrastPolicy) {
    if cell.fg == RColor::Reset || cell.bg == RColor::Reset {
        return;
    }

    let fg = from_cell_color(cell.fg);
    let bg = from_cell_color(cell.bg);
    cell.fg = match policy {
        ContrastPolicy::Off => cell.fg,
        ContrastPolicy::Wcag => to_cell_color(readable_text_color(Some(fg), bg)),
        ContrastPolicy::BlackOrWhite => {
            to_cell_color(readable_text_color_black_or_white(Some(fg), bg))
        }
        ContrastPolicy::Apca => to_cell_color(readable_text_color_apca(Some(fg), bg)),
    };
}

pub(crate) fn apply_color_transforms_to_cell(
    cell: &mut Cell,
    fg_transform: Option<ColorTransform>,
    bg_transform: Option<ColorTransform>,
    terminal_bg: Option<RColor>,
) {
    let mut dim_cell = false;
    if let Some(transform) = bg_transform {
        // Update the background first so later foreground opacity uses
        // the faded backdrop, not the stale pre-fade one.
        let bg_source = if cell.bg == RColor::Reset {
            terminal_bg.unwrap_or(cell.bg)
        } else {
            cell.bg
        };
        let (bg, dim) = transform_cell_color(bg_source, transform, terminal_bg, true);
        // A transparent cell the transform leaves at the terminal's own background stays
        // transparent, rather than turning into an opaque copy of that color.
        if !(cell.bg == RColor::Reset && Some(bg) == terminal_bg) {
            cell.bg = bg;
        }
        dim_cell |= dim;
    }
    if let Some(transform) = fg_transform {
        let skip_fg = matches!(transform, ColorTransform::Dim(_))
            && terminal_bg.is_some_and(|tbg| cell.bg == RColor::Reset && cell.fg == tbg);
        if !skip_fg {
            let backdrop = if cell.bg == RColor::Reset {
                terminal_bg
            } else {
                Some(cell.bg)
            };
            let (fg, dim) = transform_cell_color(cell.fg, transform, backdrop, true);
            cell.fg = fg;
            dim_cell |= dim;
        }
    }
    if dim_cell {
        cell.modifier.insert(RMod::DIM);
    }
}

pub(crate) fn apply_effect_style_clipped(
    f: &mut crate::render::Frame<'_>,
    rect: Rect,
    style: Style,
    clip_rect: Option<Rect>,
    terminal_bg: Option<RColor>,
) {
    let mut draw_rect = rect;
    if let Some(clip) = clip_rect {
        draw_rect = draw_rect.intersection(&clip);
    }
    if draw_rect.is_empty() {
        return;
    }

    // Late-bound transform strengths resolve once for the pass, not once per cell.
    let fg_transform = dedupe_effect_transform(style.fg_transform, style.dim_amount, style.tint)
        .map(ColorTransform::resolved);
    let bg_transform = dedupe_effect_transform(style.bg_transform, style.dim_amount, style.tint)
        .map(ColorTransform::resolved);

    if style.dim_amount.is_none()
        && style.tint.is_none()
        && fg_transform.is_none()
        && bg_transform.is_none()
        && style.contrast_policy.is_none()
    {
        return;
    }

    let r_rect = to_buffer_rect(draw_rect);
    let intersection = f.area().intersection(r_rect);
    if intersection.width == 0 || intersection.height == 0 {
        return;
    }

    let buf = f.buffer_mut();
    let mut tint_cache = style.tint.map(|_| CellTintCache::new());
    for y in intersection.y..intersection.y + intersection.height {
        for x in intersection.x..intersection.x + intersection.width {
            if let Some(cell) = buf.cell_mut((x, y)) {
                if let Some(amount) = style.dim_amount {
                    apply_dim_amount_to_cell(cell, amount, terminal_bg);
                }
                apply_color_transforms_to_cell(cell, fg_transform, bg_transform, terminal_bg);
                if let (Some((tint, alpha)), Some(cache)) = (style.tint, tint_cache.as_mut()) {
                    // Resolve Reset bg against the terminal bg so a scrim
                    // darkens the underlying terminal uniformly instead of
                    // collapsing to pure black (blend_toward treats Reset as
                    // (0,0,0)). When terminal_bg is unknown, leave the cell
                    // untinted — its rendered color is unknowable.
                    let bg_source = if cell.bg == RColor::Reset {
                        terminal_bg
                    } else {
                        Some(cell.bg)
                    };
                    let mut dim_cell = false;
                    if let Some(bg) = bg_source {
                        let (tinted, dim) = cache.tint(bg, tint, alpha);
                        // As in `apply_color_transforms_to_cell`: a transparent cell left at the
                        // terminal's background stays transparent.
                        if !(cell.bg == RColor::Reset && Some(tinted) == terminal_bg) {
                            cell.bg = tinted;
                        }
                        dim_cell |= dim;
                    }
                    if cell.fg != RColor::Reset {
                        let (tinted, dim) = cache.tint(cell.fg, tint, alpha);
                        cell.fg = tinted;
                        dim_cell |= dim;
                    }
                    if dim_cell {
                        cell.modifier.insert(RMod::DIM);
                    }
                }
                if let Some(policy) = style.contrast_policy {
                    apply_contrast_policy_to_cell(cell, policy);
                }
            }
        }
    }
}

/// What an overlay backdrop does to the background of a cell it covers, at full opacity.
///
/// A terminal image is not cells, so the backdrop's pass over the buffer cannot reach it. This is
/// the same background transform as [`apply_effect_style_clipped`] after the backdrop's fill, in
/// the same order, lifted out so image pixels can be put through it and come out matching the
/// cells beside them.
///
/// Foreground-only parts of the style are left out: a picture reads as surface, not as text, and
/// the backdrop's `fg` does not apply at full opacity in the first place.
#[cfg(feature = "image")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct BackdropBackgroundEffect {
    fill: Option<RColor>,
    dim_amount: Option<u32>,
    transform: Option<ColorTransform>,
    tint: Option<(Color, u32)>,
    terminal_bg: Option<RColor>,
}

#[cfg(feature = "image")]
impl BackdropBackgroundEffect {
    /// The effect of a backdrop `style`, or `None` when it leaves cell backgrounds alone.
    pub(crate) fn from_style(style: Style, terminal_bg: Option<RColor>) -> Option<Self> {
        // Resolved here, not in `apply_rgb`, so the host palette is part of the effect's identity
        // and a recolored image is redone when the palette changes.
        let fill = style
            .bg
            .and_then(|bg| super::convert::paint_to_cell_bg(bg, terminal_bg.map(from_cell_color)))
            .map(resolve_host_palette_cell);
        // Resolved here for the same reason as the fill: a transform's own colors are part of what
        // the effect does to pixels. A late-bound strength is recorded at the value it settles on,
        // or left out when it never settles, so the effect's identity - and the image cache keyed
        // by it - holds still while the cells around the image animate.
        let transform = dedupe_effect_transform(style.bg_transform, style.dim_amount, style.tint)
            .and_then(ColorTransform::settled)
            .map(|transform| transform.map_colors(resolve_host_palette_color));
        if fill.is_none()
            && style.dim_amount.is_none()
            && transform.is_none()
            && style.tint.is_none()
        {
            return None;
        }
        Some(Self {
            fill,
            dim_amount: style.dim_amount.map(f32::to_bits),
            transform,
            tint: style
                .tint
                .map(|(color, alpha)| (resolve_host_palette_color(color), alpha.to_bits())),
            terminal_bg,
        })
    }

    /// Whether each channel of [`Self::apply_rgb`] depends only on the same input channel, so three
    /// 256-entry tables can stand in for it. Fills, dims, tints, and blends work channel by
    /// channel; `Elevate` weighs a color's luminance and keeps its hue, which mixes them.
    pub(crate) fn is_per_channel(&self) -> bool {
        !matches!(self.transform, Some(ColorTransform::Elevate(_)))
    }

    /// The color a cell background of `rgb` ends up after the backdrop.
    pub(crate) fn apply_rgb(&self, rgb: (u8, u8, u8)) -> (u8, u8, u8) {
        let mut color = match self.fill {
            Some(RColor::Reset) => self.terminal_bg.unwrap_or(RColor::Rgb(rgb.0, rgb.1, rgb.2)),
            Some(fill) => fill,
            None => RColor::Rgb(rgb.0, rgb.1, rgb.2),
        };
        if let Some(amount) = self.dim_amount {
            let (dimmed, _) = dim_cell_color_on_palette(color, f32::from_bits(amount));
            if dimmed != RColor::Reset {
                color = dimmed;
            }
        }
        if let Some(transform) = self.transform {
            color = transform_cell_color(color, transform, self.terminal_bg, true).0;
        }
        if let Some((tint, alpha)) = self.tint {
            color = tint_cell_color_on_palette(color, tint, f32::from_bits(alpha)).0;
        }
        from_cell_color(color).to_rgb().unwrap_or(rgb)
    }
}

const CELL_TINT_CACHE_CAP: usize = 32;

pub(crate) struct CellTintCache {
    entries: [Option<(RColor, (RColor, bool))>; CELL_TINT_CACHE_CAP],
    len: usize,
}

impl CellTintCache {
    pub(crate) fn new() -> Self {
        Self {
            entries: [None; CELL_TINT_CACHE_CAP],
            len: 0,
        }
    }

    /// Tint `color`, keeping palette colors on-palette; see [`tint_cell_color_on_palette`].
    pub(crate) fn tint(&mut self, color: RColor, tint: Color, alpha: f32) -> (RColor, bool) {
        for entry in &self.entries[..self.len] {
            if let Some((source, tinted)) = entry
                && *source == color
            {
                return *tinted;
            }
        }

        let tinted = tint_cell_color_on_palette(color, tint, alpha);
        if self.len < CELL_TINT_CACHE_CAP {
            self.entries[self.len] = Some((color, tinted));
            self.len += 1;
        }
        tinted
    }
}

fn blend_rgb_toward(
    (r1, g1, b1): (u8, u8, u8),
    (r2, g2, b2): (u8, u8, u8),
    alpha: f32,
) -> (u8, u8, u8) {
    let alpha = alpha.clamp(0.0, 1.0);
    let blend = |a: u8, b: u8| -> u8 {
        (a as f32 * (1.0 - alpha) + b as f32 * alpha)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    (blend(r1, r2), blend(g1, g2), blend(b1, b2))
}

fn map_cell_channel_if_not_reset(
    color: RColor,
    map: impl FnOnce((u8, u8, u8)) -> (u8, u8, u8),
) -> RColor {
    if color == RColor::Reset {
        return color;
    }
    let Some(rgb) = from_cell_color(color).to_rgb() else {
        return color;
    };
    let (r, g, b) = map(rgb);
    RColor::Rgb(r, g, b)
}

pub(crate) fn monochrome_cell_color(color: RColor, strength: f32) -> RColor {
    map_cell_channel_if_not_reset(color, |(r, g, b)| {
        let gray = (0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32)
            .round()
            .clamp(0.0, 255.0) as u8;
        blend_rgb_toward((r, g, b), (gray, gray, gray), strength)
    })
}

fn nearest_palette_color((r, g, b): (u8, u8, u8), palette: &[(u8, u8, u8)]) -> (u8, u8, u8) {
    palette
        .iter()
        .copied()
        .min_by_key(|&(pr, pg, pb)| {
            let dr = r as i32 - pr as i32;
            let dg = g as i32 - pg as i32;
            let db = b as i32 - pb as i32;
            dr * dr + dg * dg + db * db
        })
        .unwrap_or((r, g, b))
}

const CGA_EFFECT_PALETTE: &[(u8, u8, u8)] =
    &[(0, 0, 0), (85, 255, 255), (255, 85, 255), (255, 255, 255)];
const GAMEBOY_EFFECT_PALETTE: &[(u8, u8, u8)] =
    &[(15, 56, 15), (48, 98, 48), (139, 172, 15), (155, 188, 15)];
const AMBER_EFFECT_PALETTE: &[(u8, u8, u8)] =
    &[(32, 16, 0), (96, 52, 8), (180, 110, 24), (255, 191, 80)];
const GREEN_EFFECT_PALETTE: &[(u8, u8, u8)] =
    &[(0, 20, 0), (0, 60, 0), (40, 140, 40), (140, 255, 140)];
const VAULTTEC_EFFECT_PALETTE: &[(u8, u8, u8)] = &[
    (0, 18, 6),
    (8, 34, 16),
    (18, 58, 28),
    (40, 104, 52),
    (92, 184, 110),
    (148, 255, 178),
];

fn visual_effect_palette(palette: &EffectPalette) -> Vec<(u8, u8, u8)> {
    match palette {
        EffectPalette::Cga => CGA_EFFECT_PALETTE.to_vec(),
        EffectPalette::Gameboy => GAMEBOY_EFFECT_PALETTE.to_vec(),
        EffectPalette::Amber => AMBER_EFFECT_PALETTE.to_vec(),
        EffectPalette::Green => GREEN_EFFECT_PALETTE.to_vec(),
        EffectPalette::Custom(colors) => colors.iter().filter_map(|c| c.to_rgb()).collect(),
    }
}

#[derive(Clone, Copy)]
enum RetroRefreshWaveCadence {
    Classic,
    VaultTec,
}

#[derive(Clone, Copy)]
pub(crate) struct RetroCrtParams {
    pub(crate) mono_strength: f32,
    pub(crate) base_dim: f32,
    pub(crate) tint: Option<(Color, f32)>,
    pub(crate) palette: &'static [(u8, u8, u8)],
    flicker_strength: f32,
    vignette_strength: f32,
    refresh_wave_cadence: RetroRefreshWaveCadence,
    pub(crate) screen_bg: Option<RColor>,
}

pub(crate) fn retro_crt_params(preset: RetroPreset) -> RetroCrtParams {
    match preset {
        RetroPreset::Amber => RetroCrtParams {
            mono_strength: 0.12,
            base_dim: 0.04,
            tint: None,
            palette: AMBER_EFFECT_PALETTE,
            flicker_strength: 0.15,
            vignette_strength: 0.0,
            refresh_wave_cadence: RetroRefreshWaveCadence::Classic,
            screen_bg: None,
        },
        RetroPreset::Green => RetroCrtParams {
            mono_strength: 0.12,
            base_dim: 0.04,
            tint: None,
            palette: GREEN_EFFECT_PALETTE,
            flicker_strength: 0.15,
            vignette_strength: 0.0,
            refresh_wave_cadence: RetroRefreshWaveCadence::Classic,
            screen_bg: None,
        },
        RetroPreset::Cga => RetroCrtParams {
            mono_strength: 0.20,
            base_dim: 0.08,
            tint: None,
            palette: CGA_EFFECT_PALETTE,
            flicker_strength: 0.15,
            vignette_strength: 0.0,
            refresh_wave_cadence: RetroRefreshWaveCadence::Classic,
            screen_bg: None,
        },
        RetroPreset::Gameboy => RetroCrtParams {
            mono_strength: 0.18,
            base_dim: 0.08,
            tint: None,
            palette: GAMEBOY_EFFECT_PALETTE,
            flicker_strength: 0.15,
            vignette_strength: 0.0,
            refresh_wave_cadence: RetroRefreshWaveCadence::Classic,
            screen_bg: None,
        },
        RetroPreset::VaultTec => RetroCrtParams {
            mono_strength: 0.16,
            base_dim: 0.30,
            tint: Some((Color::rgb(120, 255, 170), 0.15)),
            palette: VAULTTEC_EFFECT_PALETTE,
            flicker_strength: 0.035,
            vignette_strength: 0.46,
            refresh_wave_cadence: RetroRefreshWaveCadence::VaultTec,
            // Keep the substrate dark enough that explicit panel fills stay
            // visually above the CRT glass after quantize + tint + dim.
            screen_bg: Some(RColor::Rgb(0, 18, 6)),
        },
    }
}

pub(crate) fn palette_quantize_cell_color(color: RColor, palette: &[(u8, u8, u8)]) -> RColor {
    map_cell_channel_if_not_reset(color, |rgb| nearest_palette_color(rgb, palette))
}

fn rainbow_wave_color(x: i16, y: i16, phase: u64, effect: &VisualEffect) -> (u8, u8, u8, f32) {
    let VisualEffect::RainbowWave {
        blend,
        frequency,
        speed,
        axis,
    } = effect
    else {
        return (255, 255, 255, 0.0);
    };

    let pos = match axis {
        EffectAxis::Horizontal => x as f32,
        EffectAxis::Vertical => y as f32,
        EffectAxis::Diagonal => (x as f32 + y as f32) * 0.707_106_77,
    };
    // These factors keep the spatial and temporal wave speeds legible in a
    // terminal cell grid without making neighboring cells flicker too sharply.
    let theta = pos * *frequency * 0.08 + phase as f32 * *speed * 0.04;
    // Offsets are 0, 2pi/3, and 4pi/3 so the three channels stay evenly
    // distributed around the color cycle.
    let wave = |phase_off: f32| -> u8 {
        (((theta + phase_off).sin() * 0.5 + 0.5) * 255.0_f32)
            .round()
            .clamp(0.0, 255.0) as u8
    };

    (
        wave(0.0),
        wave(2.094_395_2),
        wave(4.188_790_3),
        blend.clamp(0.0, 1.0),
    )
}

/// Normalized coordinate along `axis` in `[0.0, 1.0]` within `bounds`, then sine-eased
/// mirrored gradient phase (same temporal scaling as [`rainbow_wave_color`]).
pub(crate) fn gradient_sample_t(
    x: i16,
    y: i16,
    phase: u64,
    bounds: Rect,
    frequency: f32,
    speed: f32,
    axis: EffectAxis,
) -> f64 {
    let bw = bounds.w.max(1) as f32;
    let bh = bounds.h.max(1) as f32;
    let bx = bounds.x as f32;
    let by = bounds.y as f32;
    let lx = ((x as f32 - bx + 0.5) / bw).clamp(0.0, 1.0);
    let ly = ((y as f32 - by + 0.5) / bh).clamp(0.0, 1.0);
    let pos = match axis {
        EffectAxis::Horizontal => lx,
        EffectAxis::Vertical => ly,
        EffectAxis::Diagonal => ((lx + ly) * 0.5).clamp(0.0, 1.0),
    };
    let freq = frequency.max(f32::EPSILON);
    let theta = (pos * freq + phase as f32 * speed * 0.04) * std::f32::consts::TAU;
    let t = theta.cos().mul_add(-0.5, 0.5);
    t as f64
}

fn gradient_wave_rgb_alpha(
    x: i16,
    y: i16,
    phase: u64,
    bounds: Rect,
    effect: &VisualEffect,
) -> (u8, u8, u8, f32) {
    let VisualEffect::Gradient {
        gradient,
        blend,
        frequency,
        speed,
        axis,
    } = effect
    else {
        return (255, 255, 255, 0.0);
    };

    let t = gradient_sample_t(x, y, phase, bounds, *frequency, *speed, *axis);
    let c = gradient.color_at(t);
    let (r, g, b) = c.to_rgb().unwrap_or((255, 255, 255));
    (r, g, b, blend.clamp(0.0, 1.0))
}

struct RetroRefreshWave {
    center_y: f32,
    half_height: f32,
    brightness: f32,
    distortion: f32,
    tail_length: f32,
    tail_brightness: f32,
}

struct RetroRefreshWaveArgs {
    half_height: f32,
    brightness: f32,
    distortion: f32,
    tail_length: f32,
    tail_brightness: f32,
}

fn build_retro_refresh_wave(
    bounds: Rect,
    progress: f32,
    flicker: f32,
    args: RetroRefreshWaveArgs,
) -> RetroRefreshWave {
    let flicker = flicker.clamp(0.0, 1.0);
    let expanded_half_height = args.half_height + flicker * 2.0;
    let expanded_tail_length = args.tail_length + flicker * 2.0;
    let travel_margin = expanded_half_height + expanded_tail_length;
    let start_y = bounds.y as f32 - travel_margin;
    let end_y = bounds.y as f32 + bounds.h.saturating_sub(1) as f32 + travel_margin;

    RetroRefreshWave {
        center_y: start_y + progress.clamp(0.0, 1.0) * (end_y - start_y),
        half_height: expanded_half_height,
        brightness: args.brightness + flicker * 0.10,
        distortion: args.distortion + flicker * 0.6,
        tail_length: expanded_tail_length,
        tail_brightness: args.tail_brightness + flicker * 0.05,
    }
}

fn vaulttec_hash_u64(mut x: u64) -> u64 {
    x ^= x >> 30;
    x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

fn vaulttec_companion_delay(tick: u64) -> Option<u64> {
    let h = vaulttec_hash_u64(tick ^ 0xd31a_0f27_b8c3_9e11);
    if h % 100 < 35 {
        Some(4 + ((h >> 9) % 25))
    } else {
        None
    }
}

struct VaultTecWaveSpawnArgs {
    dimmer: f32,
    half_height: f32,
    tail_length: f32,
}

fn push_vaulttec_wave_if_active(
    waves: &mut Vec<RetroRefreshWave>,
    phase: u64,
    start_tick: u64,
    life: u64,
    flicker: f32,
    bounds: Rect,
    args: VaultTecWaveSpawnArgs,
) {
    if phase < start_tick {
        return;
    }
    let age = phase - start_tick;
    if age >= life {
        return;
    }

    let progress = age as f32 / (life.saturating_sub(1).max(1)) as f32;
    let mut wave = build_retro_refresh_wave(
        bounds,
        progress,
        flicker,
        RetroRefreshWaveArgs {
            half_height: args.half_height,
            brightness: 0.018,
            distortion: 0.0,
            tail_length: args.tail_length,
            tail_brightness: 0.022,
        },
    );
    wave.brightness *= args.dimmer;
    wave.tail_brightness *= args.dimmer;
    waves.push(wave);
}

fn retro_crt_refresh_wave_at_phase(
    bounds: Rect,
    phase: u64,
    flicker: f32,
) -> Option<RetroRefreshWave> {
    if flicker <= 0.0 || bounds.h == 0 {
        return None;
    }

    let (
        window,
        start_mod,
        len_base,
        len_var,
        half_height,
        brightness,
        distortion,
        tail_length,
        tail_brightness,
    ) = (104u64, 46u64, 22u64, 12u64, 1.5, 0.08, 0.6, 1.8, 0.02);
    let segment = phase / window;
    let tick = phase % window;
    let start = segment.wrapping_mul(23) % start_mod;
    let len = len_base + (segment.wrapping_mul(7) % len_var.max(1));
    if tick < start || tick >= start + len {
        return None;
    }

    let progress = (tick - start) as f32 / (len.saturating_sub(1).max(1)) as f32;
    Some(build_retro_refresh_wave(
        bounds,
        progress,
        flicker,
        RetroRefreshWaveArgs {
            half_height,
            brightness,
            distortion,
            tail_length,
            tail_brightness,
        },
    ))
}

fn retro_crt_refresh_waves(
    bounds: Rect,
    phase: u64,
    cadence: RetroRefreshWaveCadence,
    flicker: f32,
) -> Vec<RetroRefreshWave> {
    if matches!(cadence, RetroRefreshWaveCadence::VaultTec) {
        // Non-cyclic scheduler: spawn bands from absolute phase ticks using
        // deterministic pseudo-random slots. Each band owns its own lifecycle.
        let life = 280u64;
        let slot = 160u64;
        let lookback = life + slot * 2;
        let start = phase.saturating_sub(lookback);
        let first_slot = start / slot;
        let last_slot = phase / slot;
        let mut waves = Vec::new();

        for slot_index in first_slot..=last_slot {
            let slot_start = slot_index * slot;
            let h = vaulttec_hash_u64(slot_index ^ 0x8b9d_26af_31c4_17d3);
            let primary_start = slot_start + (h % 100);

            push_vaulttec_wave_if_active(
                &mut waves,
                phase,
                primary_start,
                life,
                flicker,
                bounds,
                VaultTecWaveSpawnArgs {
                    dimmer: 1.0,
                    half_height: 7.6,
                    tail_length: 38.0,
                },
            );

            if let Some(delay) = vaulttec_companion_delay(primary_start) {
                push_vaulttec_wave_if_active(
                    &mut waves,
                    phase,
                    primary_start + delay,
                    life,
                    flicker,
                    bounds,
                    VaultTecWaveSpawnArgs {
                        dimmer: 0.8,
                        half_height: 1.8,
                        tail_length: 12.0,
                    },
                );
            }

            let tertiary = vaulttec_hash_u64(slot_index ^ 0x5f2c_1e88_44b1_0923);
            if tertiary % 100 < 18 {
                let delay = 20 + ((tertiary >> 7) % 36);
                push_vaulttec_wave_if_active(
                    &mut waves,
                    phase,
                    primary_start + delay,
                    life,
                    flicker,
                    bounds,
                    VaultTecWaveSpawnArgs {
                        dimmer: 0.6,
                        half_height: 3.0,
                        tail_length: 18.0,
                    },
                );
            }
        }
        return waves;
    }

    let mut waves = Vec::new();
    if let Some(wave) = retro_crt_refresh_wave_at_phase(bounds, phase, flicker) {
        waves.push(wave);
    }
    waves
}

fn retro_crt_refresh_wave_strength(y: i16, wave: &RetroRefreshWave) -> f32 {
    let dist = ((y as f32 - wave.center_y).abs() / wave.half_height).clamp(0.0, 1.0);
    let envelope = 1.0 - dist;
    envelope * envelope
}

fn retro_crt_refresh_wave_lift(y: i16, phase: u64, wave: &RetroRefreshWave) -> f32 {
    let core = retro_crt_refresh_wave_strength(y, wave) * wave.brightness;
    let tail = if y as f32 <= wave.center_y {
        let distance = (wave.center_y - y as f32) / wave.tail_length.max(1.0);
        if distance <= 1.0 {
            let ripple =
                (((y as f32 * 0.22) + phase as f32 * 0.025).sin() * 0.5 + 0.5) * 0.12 + 0.88;
            (1.0 - distance).powi(2) * wave.tail_brightness * ripple
        } else {
            0.0
        }
    } else {
        0.0
    };
    core + tail
}

fn retro_crt_vignette_dim(x: i16, y: i16, bounds: Rect, strength: f32) -> f32 {
    if strength <= 0.0 || bounds.w <= 1 || bounds.h <= 1 {
        return 0.0;
    }

    let nx = (x as f32 - bounds.x as f32) / bounds.w.saturating_sub(1) as f32;
    let ny = (y as f32 - bounds.y as f32) / bounds.h.saturating_sub(1) as f32;
    let dx = ((nx - 0.5).abs() / 0.5).clamp(0.0, 1.0);
    let dy = ((ny - 0.5).abs() / 0.5).clamp(0.0, 1.0);
    let radial = ((dx * dx + dy * dy) * 0.5).clamp(0.0, 1.0);
    radial.powf(2.2) * strength
}

pub(crate) fn strip_effect_wrappers(mut effect: &VisualEffect) -> &VisualEffect {
    loop {
        effect = match effect {
            VisualEffect::Clipped { inner, .. } | VisualEffect::Channels { inner, .. } => inner,
            _ => return effect,
        };
    }
}

pub(crate) fn cell_passes_visual_clip(
    effect: &VisualEffect,
    scope_rect: Rect,
    x: i16,
    y: i16,
) -> bool {
    let mut e = effect;
    loop {
        match e {
            VisualEffect::Clipped {
                bounds,
                mask,
                inner,
            } => {
                let lx = x.saturating_sub(scope_rect.x);
                let ly = y.saturating_sub(scope_rect.y);
                if let Some(b) = bounds
                    && !b.contains(lx, ly)
                {
                    return false;
                }
                if let Some(m) = mask
                    && !m.test_scope_local(lx, ly)
                {
                    return false;
                }
                e = inner;
            }
            VisualEffect::Channels { inner, .. } => e = inner,
            _ => return true,
        }
    }
}

fn visual_effect_channels(effect: &VisualEffect) -> (bool, bool) {
    let mut foreground = true;
    let mut background = true;
    let mut effect = effect;
    loop {
        match effect {
            VisualEffect::Channels { channels, inner } => {
                foreground &= matches!(channels, EffectChannels::Both | EffectChannels::Foreground);
                background &= matches!(channels, EffectChannels::Both | EffectChannels::Background);
                effect = inner;
            }
            VisualEffect::Clipped { inner, .. } => effect = inner,
            _ => return (foreground, background),
        }
    }
}

/// Shift the rows `wave` crosses within `intersection`. The shift follows the row relative to
/// `scope_top`, so a pass clipped to some rows shifts them as a full paint does.
fn apply_retro_crt_refresh_wave(
    buf: &mut Buffer,
    intersection: RRect,
    scope_top: i16,
    phase: u64,
    wave: &RetroRefreshWave,
    gate: &dyn Fn(u16, u16) -> bool,
) {
    if wave.distortion <= 0.0 {
        return;
    }

    let width = intersection.width as usize;
    let height = intersection.height as usize;
    let mut snapshot = Vec::with_capacity(width * height);
    for y in intersection.y..intersection.y + intersection.height {
        for x in intersection.x..intersection.x + intersection.width {
            snapshot.push(buf.cell((x, y)).cloned().unwrap_or_default());
        }
    }

    let sample = |sx: usize, sy: usize| -> &Cell { &snapshot[sy * width + sx] };
    for local_y in 0..height {
        let row_y = intersection.y as i16 + local_y as i16;
        let strength = retro_crt_refresh_wave_strength(row_y, wave);
        if strength <= 0.01 {
            continue;
        }

        let scope_y = f32::from(row_y) - f32::from(scope_top);
        let offset = (((scope_y * 0.8) + phase as f32 * 0.35).sin() * wave.distortion * strength)
            .round() as isize;
        if offset == 0 {
            continue;
        }

        for local_x in 0..width {
            let source_x = (local_x as isize + offset).clamp(0, width.saturating_sub(1) as isize);
            let dst_x = intersection.x + local_x as u16;
            let dst_y = intersection.y + local_y as u16;
            if !gate(dst_x, dst_y) {
                continue;
            }
            if let Some(cell) = buf.cell_mut((dst_x, dst_y)) {
                *cell = sample(source_x as usize, local_y).clone();
            }
        }
    }
}

fn apply_visual_effect_base_fill(
    buf: &mut Buffer,
    intersection: RRect,
    fill_color: Option<RColor>,
    gate: &dyn Fn(u16, u16) -> bool,
) {
    let Some(fill_color) = fill_color else {
        return;
    };

    for y in intersection.y..intersection.y + intersection.height {
        for x in intersection.x..intersection.x + intersection.width {
            if !gate(x, y) {
                continue;
            }
            if let Some(cell) = buf.cell_mut((x, y))
                && cell.bg == RColor::Reset
            {
                cell.bg = fill_color;
            }
        }
    }
}

struct VisualEffectCellParams<'a> {
    quantize_palette: Option<&'a [(u8, u8, u8)]>,
    retro_crt: Option<RetroCrtParams>,
    retro_refresh_waves: &'a [RetroRefreshWave],
    /// The ripple ring for this pass, or `None` when the effect is not a ripple or its
    /// animation is outside its window. Resolved once per pass: an animated radius can run an
    /// easing solver such as a cubic Bezier, which must not repeat for every cell.
    ripple: Option<RippleFrame>,
    elapsed: std::time::Duration,
    terminal_bg: Option<RColor>,
    label_overflow: Option<crate::style::LabelOverflow>,
}

fn apply_visual_effect_to_cell(
    cell: &mut Cell,
    x: i16,
    y: i16,
    phase: u64,
    effect_bounds: Rect,
    effect: &VisualEffect,
    params: &VisualEffectCellParams<'_>,
) {
    let effect = strip_effect_wrappers(effect);
    let quantize_palette = params.quantize_palette;
    let retro_crt = params.retro_crt;
    let retro_refresh_waves = params.retro_refresh_waves;
    match effect {
        VisualEffect::Monochrome { strength } => {
            cell.fg = monochrome_cell_color(cell.fg, *strength);
            cell.bg = monochrome_cell_color(cell.bg, *strength);
        }
        VisualEffect::PaletteQuantize { .. } => {
            let Some(palette) = quantize_palette else {
                return;
            };
            cell.fg = palette_quantize_cell_color(cell.fg, palette);
            cell.bg = palette_quantize_cell_color(cell.bg, palette);
        }
        VisualEffect::Scanlines { strength, spacing } => {
            let spacing = (*spacing).max(1) as i16;
            if y.rem_euclid(spacing) == 0 {
                cell.fg = dim_cell_color(cell.fg, *strength);
                cell.bg = dim_cell_color(cell.bg, *strength);
            }
        }
        VisualEffect::RainbowWave { .. } => {
            let (rr, rg, rb, alpha) = rainbow_wave_color(x, y, phase, effect);
            cell.fg = map_cell_channel_if_not_reset(cell.fg, |rgb| {
                blend_rgb_toward(rgb, (rr, rg, rb), alpha)
            });
            cell.bg = map_cell_channel_if_not_reset(cell.bg, |rgb| {
                blend_rgb_toward(rgb, (rr, rg, rb), alpha)
            });
        }
        VisualEffect::Gradient { .. } => {
            let (rr, rg, rb, alpha) = gradient_wave_rgb_alpha(x, y, phase, effect_bounds, effect);
            cell.fg = map_cell_channel_if_not_reset(cell.fg, |rgb| {
                blend_rgb_toward(rgb, (rr, rg, rb), alpha)
            });
            cell.bg = map_cell_channel_if_not_reset(cell.bg, |rgb| {
                blend_rgb_toward(rgb, (rr, rg, rb), alpha)
            });
        }
        VisualEffect::Ripple { .. } => {
            if let Some(ripple) = &params.ripple {
                apply_ripple_to_cell(cell, x, y, effect_bounds, ripple);
            }
        }
        VisualEffect::Shimmer(shimmer) => {
            apply_shimmer_to_cell(
                cell,
                x,
                y,
                effect_bounds,
                *shimmer,
                params.elapsed,
                params.terminal_bg,
            );
        }
        VisualEffect::RetroCrt {
            preset: _,
            flicker,
            scanline_strength,
        } => {
            let Some(retro_params) = retro_crt else {
                return;
            };

            cell.fg = monochrome_cell_color(cell.fg, retro_params.mono_strength);
            cell.bg = monochrome_cell_color(cell.bg, retro_params.mono_strength);

            cell.fg = palette_quantize_cell_color(cell.fg, retro_params.palette);
            cell.bg = palette_quantize_cell_color(cell.bg, retro_params.palette);

            if let Some((tint, alpha)) = retro_params.tint {
                if cell.fg != RColor::Reset {
                    cell.fg = tint_cell_color(cell.fg, tint, alpha);
                }
                if cell.bg != RColor::Reset {
                    cell.bg = tint_cell_color(cell.bg, tint, alpha);
                } else {
                    cell.bg = RColor::Reset;
                }
            }

            let scanline = VisualEffect::Scanlines {
                strength: scanline_strength.clamp(0.0, 1.0),
                spacing: 2,
            };
            let scanline_params = VisualEffectCellParams {
                quantize_palette: None,
                retro_crt: None,
                retro_refresh_waves: &[],
                ripple: None,
                elapsed: params.elapsed,
                terminal_bg: params.terminal_bg,
                label_overflow: params.label_overflow,
            };
            apply_visual_effect_to_cell(
                cell,
                x,
                y,
                phase,
                effect_bounds,
                &scanline,
                &scanline_params,
            );

            let flicker = flicker.clamp(0.0, 1.0)
                * ((phase as f32 * 0.7).sin() * 0.5 + 0.5)
                * retro_params.flicker_strength;
            let refresh_lift = retro_refresh_waves
                .iter()
                .map(|wave| retro_crt_refresh_wave_lift(y, phase, wave))
                .sum::<f32>();
            let vignette =
                retro_crt_vignette_dim(x, y, effect_bounds, retro_params.vignette_strength);
            let fg_dim =
                (retro_params.base_dim + flicker + vignette - refresh_lift).clamp(0.0, 1.0);
            cell.fg = dim_cell_color(cell.fg, fg_dim);
            cell.bg = dim_cell_color(cell.bg, fg_dim);
        }
        VisualEffect::ColorTransform { fg, bg } => {
            apply_color_transforms_to_cell(cell, *fg, *bg, params.terminal_bg);
        }
        VisualEffect::ContrastPolicy(policy) => {
            apply_contrast_policy_to_cell(cell, *policy);
        }
        VisualEffect::EdgeFade(fade) => fade.apply(
            cell,
            &EffectContext {
                x,
                y,
                bounds: effect_bounds,
                phase,
                elapsed: params.elapsed,
                terminal_bg: params.terminal_bg,
                label_overflow: params.label_overflow,
            },
        ),
        VisualEffect::Custom(effect) => {
            let ctx = EffectContext {
                x,
                y,
                bounds: effect_bounds,
                phase,
                elapsed: crate::animation::registry::render_elapsed(),
                terminal_bg: params.terminal_bg,
                label_overflow: params.label_overflow,
            };
            if effect.uses_backdrop() {
                // No pre-paint copy on this path (style and hover effects): the backdrop is the
                // cell as painted, so a compositing effect leaves it alone.
                let painted = EffectCell(cell.clone());
                EffectCell::edit(cell, |cell| {
                    effect.apply_with_backdrop(cell, &painted, &ctx)
                });
            } else {
                EffectCell::edit(cell, |cell| effect.apply(cell, &ctx));
            }
        }
        VisualEffect::Clipped { .. } | VisualEffect::Channels { .. } => {}
    }
}

/// A ripple ring resolved for one render pass: everything except the per-cell distance.
#[derive(Clone, Copy, Debug)]
struct RippleFrame {
    cx: f32,
    cy: f32,
    radius: f32,
    ring_width: f32,
    tint: Color,
    strength: f32,
}

impl RippleFrame {
    /// Resolve `effect`'s ring at `phase` within `bounds`, or `None` when `effect` is not a
    /// ripple or its animation paints nothing at `phase`.
    fn resolve(effect: &VisualEffect, phase: u64, bounds: Rect) -> Option<Self> {
        let VisualEffect::Ripple {
            origin,
            radius,
            ring_width,
            tint,
            strength,
        } = effect
        else {
            return None;
        };
        let (radius, strength_multiplier) = radius.resolve(phase)?;
        let (cx, cy) = origin.resolve(bounds.w, bounds.h);
        Some(Self {
            cx,
            cy,
            radius,
            ring_width: *ring_width,
            tint: *tint,
            strength: *strength * strength_multiplier,
        })
    }
}

fn apply_ripple_to_cell(cell: &mut Cell, x: i16, y: i16, effect_bounds: Rect, args: &RippleFrame) {
    // Convert to local cell coords. Scale y up because terminal cells are roughly
    // twice as tall as wide; one row should count like about two columns.
    let local_x = x as f32 - effect_bounds.x as f32 + 0.5;
    let local_y = y as f32 - effect_bounds.y as f32 + 0.5;
    let dist = ((local_x - args.cx).powi(2) + ((local_y - args.cy) * 2.0).powi(2)).sqrt();
    let rw = args.ring_width.max(f32::EPSILON);
    let falloff = (1.0 - ((dist - args.radius).abs() / rw)).max(0.0);
    if falloff > 0.0 {
        let alpha = falloff * args.strength;
        if cell.fg != RColor::Reset {
            cell.fg = tint_cell_color(cell.fg, args.tint, alpha);
        }
        if cell.bg != RColor::Reset {
            cell.bg = tint_cell_color(cell.bg, args.tint, alpha);
        }
    }
}

fn apply_shimmer_to_cell(
    cell: &mut Cell,
    x: i16,
    y: i16,
    effect_bounds: Rect,
    shimmer: crate::style::ShimmerEffect,
    elapsed: std::time::Duration,
    terminal_bg: Option<RColor>,
) {
    let w = effect_bounds.w.max(1) as f32;
    let h = effect_bounds.h.max(1) as f32;
    let nx = ((x as f32 - effect_bounds.x as f32) + 0.5) / w;
    let ny = ((y as f32 - effect_bounds.y as f32) + 0.5) / h;
    let position = match shimmer.axis {
        EffectAxis::Horizontal => nx,
        EffectAxis::Vertical => ny,
        EffectAxis::Diagonal => 0.5 * (nx + ny),
    }
    .clamp(0.0, 1.0);
    let alpha = shimmer.intensity_at(position, elapsed);
    if alpha <= 0.0 {
        return;
    }

    let mut dim_cell = false;
    if cell.fg != RColor::Reset {
        let (tinted, dim) = tint_cell_color_on_palette(cell.fg, shimmer.color, alpha);
        cell.fg = tinted;
        dim_cell |= dim;
    }
    let bg_source = if cell.bg == RColor::Reset {
        terminal_bg
    } else {
        Some(cell.bg)
    };
    if let Some(bg) = bg_source {
        let (tinted, dim) = tint_cell_color_on_palette(bg, shimmer.color, alpha);
        cell.bg = tinted;
        dim_cell |= dim;
    }
    if dim_cell {
        cell.modifier.insert(RMod::DIM);
    }
}

pub(crate) fn apply_visual_effects_clipped(
    f: &mut crate::render::Frame<'_>,
    rect: Rect,
    effects: &[VisualEffect],
    phase: u64,
    clip_rect: Option<Rect>,
    terminal_bg: Option<RColor>,
) {
    apply_visual_effects_over_backdrop(f, rect, effects, phase, clip_rect, terminal_bg, None);
}

/// [`apply_visual_effects_clipped`] for an effect scope that kept a copy of what lay beneath it.
///
/// Effects that read their backdrop get the matching `backdrop` cell; without one, or outside
/// it, they are handed the cell as painted. See [`crate::style::CellEffect::uses_backdrop`].
pub(crate) fn apply_visual_effects_over_backdrop(
    f: &mut crate::render::Frame<'_>,
    rect: Rect,
    effects: &[VisualEffect],
    phase: u64,
    clip_rect: Option<Rect>,
    terminal_bg: Option<RColor>,
    backdrop: Option<&BufferSnapshot>,
) -> Option<Box<dyn crate::PreparedCellEffect>> {
    apply_visual_effects(
        f,
        rect,
        effects,
        phase,
        clip_rect,
        terminal_bg,
        (backdrop, None),
    )
}

pub(crate) fn apply_label_effect(
    f: &mut crate::render::Frame<'_>,
    rect: Rect,
    effect: &VisualEffect,
    phase: u64,
    clip_rect: Option<Rect>,
    terminal_bg: Option<RColor>,
    label: (Option<&BufferSnapshot>, crate::style::LabelOverflow),
) {
    apply_visual_effects(
        f,
        rect,
        std::slice::from_ref(effect),
        phase,
        clip_rect,
        terminal_bg,
        (label.0, Some(label.1)),
    );
}

// Inspect the late-bound amount before resolving it to this frame's sample.
// A pulse that leaves a color unchanged throughout its cycle needs no special handling.
fn background_pulse(effect: &VisualEffect) -> Option<[ColorTransform; 2]> {
    let VisualEffect::ColorTransform {
        bg: Some(transform),
        ..
    } = strip_effect_wrappers(effect)
    else {
        return None;
    };
    let amount = transform.amount();
    if !amount.is_pulse() {
        return None;
    }
    let (from, to) = crate::animation::registry::render_pulse_range(amount.handle()?)?;
    (from != to).then(|| [transform.with_amount(from), transform.with_amount(to)])
}

fn apply_visual_effects(
    f: &mut crate::render::Frame<'_>,
    rect: Rect,
    effects: &[VisualEffect],
    phase: u64,
    clip_rect: Option<Rect>,
    terminal_bg: Option<RColor>,
    (backdrop, label_overflow): (Option<&BufferSnapshot>, Option<crate::style::LabelOverflow>),
) -> Option<Box<dyn crate::PreparedCellEffect>> {
    if effects.is_empty() {
        return None;
    }

    let mut draw_rect = rect;
    if let Some(clip) = clip_rect {
        draw_rect = draw_rect.intersection(&clip);
    }
    if draw_rect.is_empty() {
        return None;
    }

    // `clip_rect` limits which cells this pass paints; it never moves the effect. A partial
    // repaint clips to the damaged rows, and an effect placed by the clipped rect would draw its
    // mask, ripple, or gradient relative to those rows instead of the scope.
    let intersection = f.area().intersection(to_buffer_rect(draw_rect));
    if intersection.width == 0 || intersection.height == 0 {
        return None;
    }

    let buf = f.buffer_mut();
    let elapsed = crate::animation::registry::render_elapsed();
    let mut prepared = None;
    let mut composited_backdrop = false;
    for effect in effects {
        // Late-bound transform strengths resolve once for the pass, not once per cell.
        let pulse = background_pulse(effect);
        let resolved = effect.with_resolved_amounts();
        let effect = resolved.as_ref().unwrap_or(effect);
        let gate = |x: u16, y: u16| cell_passes_visual_clip(effect, rect, x as i16, y as i16);

        let peeled = strip_effect_wrappers(effect);
        let (apply_foreground, apply_background) = visual_effect_channels(effect);
        let (preserve_foreground, preserve_background) = match peeled {
            // EdgeFade writes only the displayed foreground, which can live in cell.bg.
            VisualEffect::EdgeFade(_) if !apply_foreground => continue,
            VisualEffect::EdgeFade(_) => (false, false),
            _ => (!apply_foreground, !apply_background),
        };
        let original_foregrounds = preserve_foreground.then(|| {
            intersection
                .positions()
                .map(|position| buf[position].fg)
                .collect::<Vec<_>>()
        });
        let original_backgrounds = preserve_background.then(|| {
            intersection
                .positions()
                .map(|position| {
                    let cell = &buf[position];
                    (cell.bg, cell.solid_background, cell.transparent)
                })
                .collect::<Vec<_>>()
        });
        let retro_crt = match peeled {
            VisualEffect::RetroCrt { preset, .. } => Some(retro_crt_params(*preset)),
            _ => None,
        };
        let fill_color = match peeled {
            VisualEffect::ColorTransform { .. }
            | VisualEffect::ContrastPolicy(_)
            | VisualEffect::Shimmer(_)
            | VisualEffect::EdgeFade(_)
            | VisualEffect::Custom(_) => None,
            _ => retro_crt
                .and_then(|params| params.screen_bg)
                .or(terminal_bg),
        };
        apply_visual_effect_base_fill(buf, intersection, fill_color, &gate);

        let retro_refresh_waves = match peeled {
            VisualEffect::RetroCrt { flicker, .. } => retro_crt_refresh_waves(
                rect,
                phase,
                retro_crt
                    .map(|params| params.refresh_wave_cadence)
                    .unwrap_or(RetroRefreshWaveCadence::Classic),
                *flicker,
            ),
            _ => Vec::new(),
        };
        for wave in &retro_refresh_waves {
            apply_retro_crt_refresh_wave(buf, intersection, rect.y, phase, wave, &gate);
        }
        let quantize_palette = match peeled {
            VisualEffect::PaletteQuantize { palette } => Some(visual_effect_palette(palette)),
            _ => None,
        };
        let quantize_palette = quantize_palette.as_deref();
        let prepared_custom = match peeled {
            VisualEffect::Custom(effect) => effect.prepare(&EffectPrepareContext {
                bounds: rect,
                phase,
                elapsed,
                terminal_bg,
                label_overflow,
            }),
            _ => None,
        };
        let cell_params = VisualEffectCellParams {
            quantize_palette,
            retro_crt,
            retro_refresh_waves: retro_refresh_waves.as_slice(),
            ripple: RippleFrame::resolve(peeled, phase, rect),
            elapsed,
            terminal_bg,
            label_overflow,
        };
        let reads_backdrop = peeled.uses_backdrop();
        composited_backdrop |= reads_backdrop;
        for y in intersection.y..intersection.y + intersection.height {
            for x in intersection.x..intersection.x + intersection.width {
                if !gate(x, y) {
                    continue;
                }
                if let Some(cell) = buf.cell_mut((x, y)) {
                    // Even at the trough of a pulse, keep a moving background concrete.
                    // Converting that one frame to SGR 49 would flash on translucent terminals.
                    if apply_background && let Some(endpoints) = pulse {
                        let source = if cell.bg == RColor::Reset {
                            terminal_bg.unwrap_or(cell.bg)
                        } else {
                            cell.bg
                        };
                        cell.solid_background |= endpoints.into_iter().any(|transform| {
                            transform_cell_color(source, transform, terminal_bg, true).0 != source
                        });
                    }
                    match peeled {
                        VisualEffect::Custom(effect) => {
                            let ctx = EffectContext {
                                x: x as i16,
                                y: y as i16,
                                bounds: rect,
                                phase,
                                elapsed,
                                terminal_bg,
                                label_overflow,
                            };
                            if reads_backdrop {
                                let painted;
                                let under =
                                    match backdrop.and_then(|under| under.effect_cell_at(x, y)) {
                                        Some(under) => under,
                                        None => {
                                            painted = EffectCell(cell.clone());
                                            &painted
                                        }
                                    };
                                EffectCell::edit(cell, |cell| {
                                    if let Some(prepared) = prepared_custom.as_deref() {
                                        prepared.apply_with_backdrop(cell, under, &ctx);
                                    } else {
                                        effect.apply_with_backdrop(cell, under, &ctx);
                                    }
                                });
                            } else if let Some(prepared) = prepared_custom.as_deref() {
                                EffectCell::edit(cell, |cell| prepared.apply(cell, &ctx));
                            } else {
                                EffectCell::edit(cell, |cell| effect.apply(cell, &ctx));
                            }
                        }
                        _ => apply_visual_effect_to_cell(
                            cell,
                            x as i16,
                            y as i16,
                            phase,
                            rect,
                            effect,
                            &cell_params,
                        ),
                    }
                }
            }
        }
        // Native corners expose a second background within a cell. Keep
        // the same prepared pass for those pixels, including its clock.
        if effects.len() == 1 && reads_backdrop {
            prepared = prepared_custom;
        }
        for (index, position) in intersection.positions().enumerate() {
            if let Some(cell) = buf.cell_mut(position) {
                if let Some(foregrounds) = &original_foregrounds {
                    cell.fg = foregrounds[index];
                }
                if let Some(backgrounds) = &original_backgrounds {
                    let (bg, solid, transparent) = backgrounds[index];
                    cell.bg = bg;
                    cell.solid_background = solid;
                    // Discard the coverage of a masked background fill, but
                    // keep any glyph the effect painted on the empty surface.
                    if transparent && cell.symbol() == " " {
                        cell.transparent = true;
                    }
                }
            }
        }
    }

    if composited_backdrop {
        normalize_wide_grapheme_rows(buf, intersection);
    }
    prepared
}

fn normalize_wide_grapheme_rows(buf: &mut Buffer, affected: RRect) {
    buf.normalize(affected);
}

#[cfg(test)]
mod wide_grapheme_tests {
    use super::*;

    #[test]
    fn normalization_checks_a_leader_before_the_affected_region() {
        let mut buf = Buffer::empty(RRect::new(0, 0, 8, 1));
        buf[(1, 0)].set_symbol("你");
        buf[(2, 0)].set_symbol("B");
        buf[(5, 0)].set_symbol("你");
        buf[(6, 0)].set_symbol("Z");

        normalize_wide_grapheme_rows(&mut buf, RRect::new(2, 0, 1, 1));

        assert_eq!(buf[(2, 0)].symbol(), " ");
        assert_eq!(buf[(6, 0)].symbol(), "Z");
    }

    /// An image anchor's symbol is an escape sequence many characters long. Read as text it
    /// spans the row, and normalizing it erased every image cell after the first under a reveal.
    #[test]
    fn normalization_keeps_cells_after_a_declared_width_anchor() {
        let mut buf = Buffer::empty(RRect::new(0, 0, 8, 1));
        for x in 0..8 {
            buf[(x, 0)].set_symbol_width("\x1b[s\x1b[38;2;1;2;3m\u{10EEEE}\x1b[u", 1);
        }
        let anchor = buf[(0, 0)].clone();

        normalize_wide_grapheme_rows(&mut buf, RRect::new(0, 0, 8, 1));

        for x in 0..8 {
            assert_eq!(buf[(x, 0)], anchor, "anchor {x} was cleared");
        }
    }

    #[test]
    fn normalization_clears_a_continuation_after_the_affected_region() {
        let mut buf = Buffer::empty(RRect::new(0, 0, 8, 1));
        buf[(2, 0)].set_symbol("你");
        buf[(3, 0)].set_symbol("B");

        normalize_wide_grapheme_rows(&mut buf, RRect::new(2, 0, 1, 1));

        assert_eq!(buf[(3, 0)].symbol(), " ");
    }
}

pub(crate) fn tint_cell_color(color: RColor, tint: Color, alpha: f32) -> RColor {
    if matches!(tint, Color::Transparent | Color::Backdrop | Color::Reset) {
        return color;
    }

    let our = match color {
        RColor::Reset => Color::Reset,
        RColor::Black => Color::Black,
        RColor::Red => Color::Red,
        RColor::Green => Color::Green,
        RColor::Yellow => Color::Yellow,
        RColor::Blue => Color::Blue,
        RColor::Magenta => Color::Magenta,
        RColor::Cyan => Color::Cyan,
        RColor::Gray => Color::Gray,
        RColor::DarkGray => Color::DarkGray,
        RColor::LightRed => Color::LightRed,
        RColor::LightGreen => Color::LightGreen,
        RColor::LightYellow => Color::LightYellow,
        RColor::LightBlue => Color::LightBlue,
        RColor::LightMagenta => Color::LightMagenta,
        RColor::LightCyan => Color::LightCyan,
        RColor::White => Color::White,
        RColor::Indexed(i) => Color::Indexed(i),
        RColor::Rgb(r, g, b) => Color::Rgb(r, g, b),
    };

    match our.blend_toward(tint, alpha) {
        Color::Rgb(r, g, b) => RColor::Rgb(r, g, b),
        _ => color,
    }
}

#[cfg(test)]
mod palette_fidelity_tests {
    use super::super::style_resolve::push_render_host_palette;
    use super::*;

    #[test]
    fn opacity_keeps_palette_color_and_dims_instead_of_emitting_truecolor() {
        // A named (palette) foreground must survive an opacity fade as the same named
        // color so the terminal palette still resolves it; de-emphasis is carried by DIM.
        let mut cell = Cell::default();
        cell.set_fg(RColor::LightCyan);
        apply_color_transforms_to_cell(
            &mut cell,
            Some(ColorTransform::opacity(0.4)),
            None,
            Some(RColor::Black),
        );
        assert_eq!(
            cell.fg,
            RColor::LightCyan,
            "palette fg must stay on-palette"
        );
        assert!(
            cell.modifier.contains(RMod::DIM),
            "darkened palette fg should gain DIM"
        );
    }

    #[test]
    fn opacity_still_blends_truecolor_foregrounds() {
        // Truecolor inputs keep blending exactly as before (no behavior change).
        let mut cell = Cell::default();
        cell.set_fg(RColor::Rgb(0, 255, 255));
        cell.set_bg(RColor::Black);
        apply_color_transforms_to_cell(
            &mut cell,
            Some(ColorTransform::opacity(0.4)),
            None,
            Some(RColor::Black),
        );
        std::assert_matches!(
            cell.fg,
            RColor::Rgb(..),
            "truecolor fg should remain blended truecolor, got {:?}",
            cell.fg
        );
        assert!(!cell.modifier.contains(RMod::DIM));
    }

    #[test]
    fn transform_preserves_indexed_palette_colors() {
        let (color, dim) = transform_cell_color(
            RColor::Indexed(14),
            ColorTransform::opacity(0.3),
            Some(RColor::Black),
            true,
        );
        assert_eq!(color, RColor::Indexed(14));
        assert!(dim);
    }

    fn apply_style_to_cell(cell: Cell, style: Style) -> Cell {
        let mut term = crate::backend::terminal::Terminal::new(
            crate::backend::terminal::TestBackend::new(1, 1),
        )
        .unwrap();
        let mut out = None;
        term.draw(|f| {
            *f.buffer_mut().cell_mut((0, 0)).unwrap() = cell.clone();
            let rect = Rect {
                x: 0,
                y: 0,
                w: 1,
                h: 1,
            };
            apply_effect_style_clipped(f, rect, style, None, Some(RColor::Rgb(0x13, 0x14, 0x1a)));
            out = f.buffer_mut().cell((0, 0)).cloned();
        })
        .unwrap();
        out.unwrap()
    }

    #[test]
    fn dim_by_keeps_chromatic_palette_colors_and_dims_instead() {
        let mut cell = Cell::default();
        cell.set_fg(RColor::Cyan);
        let cell = apply_style_to_cell(cell, Style::new().dim_by(0.6));
        assert_eq!(cell.fg, RColor::Cyan, "palette fg must stay on-palette");
        assert!(cell.modifier.contains(RMod::DIM));
    }

    #[test]
    fn dim_by_still_darkens_grayscale_palette_and_truecolor() {
        let mut cell = Cell::default();
        cell.set_fg(RColor::DarkGray);
        cell.set_bg(RColor::Rgb(0, 200, 200));
        let cell = apply_style_to_cell(cell, Style::new().dim_by(0.6));
        std::assert_matches!(cell.fg, RColor::Rgb(..), "got {:?}", cell.fg);
        std::assert_matches!(cell.bg, RColor::Rgb(..), "got {:?}", cell.bg);
        assert!(!cell.modifier.contains(RMod::DIM));
    }

    #[test]
    fn tint_by_keeps_palette_colors_and_dims_instead() {
        let mut cell = Cell::default();
        cell.set_fg(RColor::Yellow);
        let cell = apply_style_to_cell(cell, Style::new().tint_by(Color::Rgb(0, 0, 40), 0.5));
        assert_eq!(cell.fg, RColor::Yellow, "palette fg must stay on-palette");
        std::assert_matches!(cell.bg, RColor::Rgb(..), "Reset bg tints the terminal bg");
        assert!(cell.modifier.contains(RMod::DIM));
    }

    /// A theme whose ANSI colors are nowhere near the standard values, like the pale cyan and
    /// teal-tinted gray of a real terminal theme.
    fn themed_palette() -> [Color; 16] {
        let mut palette = [Color::Rgb(0, 0, 0); 16];
        palette[3] = Color::Rgb(0xc9, 0xa8, 0x78);
        palette[4] = Color::Rgb(0x60, 0x80, 0xc0);
        palette[6] = Color::Rgb(0x7b, 0xa6, 0xa3);
        palette[8] = Color::Rgb(0x61, 0x78, 0x77);
        palette
    }

    /// Host colors from a terminal that answered OSC 4 for the themed slots only. The rest hold the
    /// standard ANSI stand-ins, as they do after a partial reply.
    fn themed_host() -> crate::style::HostTerminalColors {
        let palette = themed_palette();
        let reported = [3, 4, 6, 8];
        crate::style::HostTerminalColors {
            ansi: std::array::from_fn(|slot| {
                if reported.contains(&slot) {
                    palette[slot]
                } else {
                    let (r, g, b) = Color::Indexed(slot as u8).to_rgb().unwrap();
                    Color::Rgb(r, g, b)
                }
            }),
            ansi_reported: reported.iter().fold(0, |mask, slot| mask | (1 << slot)),
            fg: Color::Rgb(230, 230, 230),
            bg: Color::Rgb(0x13, 0x14, 0x1a),
            cursor: None,
        }
    }

    fn rgb(color: Color) -> RColor {
        to_cell_color(color)
    }

    /// A transform's own colors are palette colors too: tinting toward `Blue` means the terminal's
    /// blue, and the image path has to recolor toward the same one.
    #[test]
    fn transform_targets_resolve_from_the_host_palette() {
        let palette = themed_palette();
        let _scope = push_render_host_palette(Some(themed_host()));
        let source = Color::Rgb(200, 200, 200);
        for transform in [
            ColorTransform::tint(Color::Blue, 0.5),
            ColorTransform::OpacityToward {
                factor: 0.5.into(),
                target: Color::Blue,
            },
        ] {
            let (color, dim) =
                transform_cell_color(rgb(source), transform, Some(RColor::Black), true);
            assert_eq!(
                color,
                rgb(source.blend_toward(palette[4], 0.5)),
                "{transform:?}"
            );
            assert!(!dim);
        }
    }

    #[cfg(feature = "image")]
    #[test]
    fn a_backdrop_transform_target_is_part_of_the_image_effect() {
        let terminal_bg = Some(RColor::Rgb(0x13, 0x14, 0x1a));
        let style = Style::new().transform_bg(ColorTransform::tint(Color::Blue, 0.5));
        let (resolved, effect) = {
            let _scope = push_render_host_palette(Some(themed_host()));
            (
                BackdropBackgroundEffect::from_style(style, terminal_bg).unwrap(),
                transform_cell_color(
                    RColor::Rgb(200, 100, 50),
                    ColorTransform::tint(Color::Blue, 0.5),
                    terminal_bg,
                    true,
                )
                .0,
            )
        };
        let RColor::Rgb(r, g, b) = effect else {
            panic!("a truecolor source blends to truecolor");
        };
        assert_eq!(
            resolved.apply_rgb((200, 100, 50)),
            (r, g, b),
            "the image recolors toward the terminal's blue even outside the draw's scope"
        );
        assert_ne!(
            Some(resolved),
            BackdropBackgroundEffect::from_style(style, terminal_bg),
            "a palette change gives the effect a new identity, so a cached recolor is redone"
        );
    }

    /// A slot the terminal did not report holds a standard-ANSI stand-in, not what the terminal
    /// shows. Blending from it would bypass the theme, so the color stays on-palette.
    #[test]
    fn an_unreported_slot_stays_on_palette() {
        let _scope = push_render_host_palette(Some(themed_host()));
        let mut cell = Cell::default();
        cell.set_fg(RColor::Red);
        let cell = apply_style_to_cell(cell, Style::new().dim_by(0.6));
        assert_eq!(cell.fg, RColor::Red, "slot 1 was never reported");
        assert!(cell.modifier.contains(RMod::DIM));
        assert_eq!(resolve_host_palette_color(Color::Red), Color::Red);
    }

    #[test]
    fn dim_by_blends_palette_colors_exactly_from_the_host_palette() {
        let palette = themed_palette();
        let _scope = push_render_host_palette(Some(themed_host()));
        for (named, slot) in [
            (RColor::Cyan, 6),
            (RColor::DarkGray, 8),
            (RColor::Indexed(3), 3),
        ] {
            let mut cell = Cell::default();
            cell.set_fg(named);
            let cell = apply_style_to_cell(cell, Style::new().dim_by(0.6));
            assert_eq!(cell.fg, rgb(palette[slot].dim_by(0.6)), "{named:?}");
            assert!(!cell.modifier.contains(RMod::DIM), "{named:?}");
        }
    }

    #[test]
    fn tint_by_resolves_the_source_and_the_tint_from_the_host_palette() {
        let palette = themed_palette();
        let _scope = push_render_host_palette(Some(themed_host()));
        let mut cell = Cell::default();
        cell.set_fg(RColor::Yellow);
        let cell = apply_style_to_cell(cell, Style::new().tint_by(Color::Blue, 0.5));
        assert_eq!(cell.fg, rgb(palette[3].blend_toward(palette[4], 0.5)));
        assert!(!cell.modifier.contains(RMod::DIM));
    }

    #[test]
    fn opacity_blends_palette_colors_exactly_from_the_host_palette() {
        let _scope = push_render_host_palette(Some(themed_host()));
        let mut cell = Cell::default();
        cell.set_fg(RColor::Cyan);
        cell.set_bg(RColor::Rgb(0, 0, 0));
        apply_color_transforms_to_cell(&mut cell, Some(ColorTransform::opacity(0.4)), None, None);
        std::assert_matches!(cell.fg, RColor::Rgb(..), "got {:?}", cell.fg);
        assert!(!cell.modifier.contains(RMod::DIM));
    }

    #[test]
    fn the_host_palette_scope_ends_with_the_draw() {
        {
            let _scope = push_render_host_palette(Some(themed_host()));
            assert_eq!(
                resolve_host_palette_color(Color::Cyan),
                Color::Rgb(0x7b, 0xa6, 0xa3)
            );
        }
        assert_eq!(resolve_host_palette_color(Color::Cyan), Color::Cyan);
        assert_eq!(
            resolve_host_palette_color(Color::Indexed(200)),
            Color::Indexed(200),
            "only the 16 ANSI slots are queried"
        );
    }

    #[cfg(feature = "image")]
    #[test]
    fn backdrop_image_effect_uses_the_host_palette_like_the_cells() {
        let _scope = push_render_host_palette(Some(themed_host()));
        let terminal_bg = Some(RColor::Rgb(0x13, 0x14, 0x1a));
        let style = Style::new().bg(Color::Blue).dim_by(0.5);
        let effect = BackdropBackgroundEffect::from_style(style, terminal_bg).unwrap();
        let mut cell = Cell::default();
        cell.set_bg(RColor::Blue);
        let RColor::Rgb(r, g, b) = apply_style_to_cell(cell, style).bg else {
            panic!("a palette fill dims to truecolor once the palette is known");
        };
        assert_eq!(effect.apply_rgb((200, 100, 50)), (r, g, b));
        let without_palette = {
            let _unknown = push_render_host_palette(None);
            BackdropBackgroundEffect::from_style(style, terminal_bg)
        };
        assert_ne!(
            Some(effect),
            without_palette,
            "the palette is part of the effect's identity, so a cached recolor is redone"
        );
    }

    #[cfg(feature = "image")]
    #[test]
    fn backdrop_image_effect_keeps_a_palette_fill_like_the_cells() {
        let terminal_bg = Some(RColor::Rgb(0x13, 0x14, 0x1a));
        for style in [
            Style::new().bg(Color::Blue).dim_by(0.5),
            Style::new()
                .bg(Color::Blue)
                .tint_by(Color::Rgb(40, 0, 0), 0.5),
        ] {
            let effect = BackdropBackgroundEffect::from_style(style, terminal_bg).unwrap();
            let mut cell = Cell::default();
            cell.set_bg(RColor::Blue);
            assert_eq!(
                apply_style_to_cell(cell, style).bg,
                RColor::Blue,
                "{style:?}"
            );
            assert_eq!(
                effect.apply_rgb((200, 100, 50)),
                Color::Blue.to_rgb().unwrap(),
                "{style:?}"
            );
        }
    }
}
