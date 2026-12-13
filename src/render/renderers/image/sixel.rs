//! SIXEL uses 256 color registers and draws six scanlines at a time.
//! Each data byte is '?' plus a vertical bit mask, least significant bit first.

use rustc_hash::FxHashMap;
use std::fmt::Write as _;

const COLORS: usize = 256;
const TRANSPARENT: u16 = u16::MAX;

type Rgb = [u8; 3];

pub(super) fn encode(rgba: &[u8], width: usize, height: usize) -> Option<String> {
    let count = width.checked_mul(height)?;
    if count == 0 || count.checked_mul(4)? != rgba.len() {
        return None;
    }
    let mut indices = Vec::with_capacity(count);
    let palette = exact(rgba, &mut indices).unwrap_or_else(|| {
        indices.clear();
        quantize(rgba, width, &mut indices)
    });

    // Square pixels both in DCS and in the raster attributes (some multiplexers
    // rewrite the former). P2=1 keeps unpainted bits transparent, including the
    // unused portion of the final six-pixel band.
    let mut out = format!("\x1bP9;1;0q\"1;1;{width};{height}");
    for (id, rgb) in palette.iter().enumerate() {
        let [r, g, b] = rgb.map(|v| (u16::from(v) * 100 + 127) / 255);
        write!(out, "#{id};2;{r};{g};{b}").ok()?;
    }
    let mut planes = vec![Vec::new(); palette.len()];
    for (i, band) in indices.chunks(width.saturating_mul(6)).enumerate() {
        if i != 0 {
            out.push('-');
        }
        draw_band(&mut out, &mut planes, band, width);
    }
    out.push_str("\x1b\\");
    Some(out)
}

// Index the visible colors in first-use order. Stop at the first color
// that needs a 257th register. Transparent pixels never consume a register.
fn exact(rgba: &[u8], indices: &mut Vec<u16>) -> Option<Vec<Rgb>> {
    let mut palette = Vec::new();
    let mut ids = FxHashMap::default();
    let mut previous = (u32::MAX, 0);
    for &[r, g, b, a] in rgba.as_chunks::<4>().0 {
        if a < 128 {
            indices.push(TRANSPARENT);
            continue;
        }
        let color = u32::from_le_bytes([r, g, b, 0]);
        if color == previous.0 {
            indices.push(previous.1);
            continue;
        }
        let id = *ids.entry(color).or_insert_with(|| {
            palette.push([r, g, b]);
            (palette.len() - 1) as u16
        });
        if palette.len() > COLORS {
            return None;
        }
        previous = (color, id);
        indices.push(id);
    }
    Some(palette)
}

#[derive(Clone, Copy, Default)]
struct Bin {
    count: u64,
    sum: [u64; 3],
}

// A smaller cube avoids clearing and traversing 32³ bins for tiny images.
#[derive(Clone, Copy)]
struct Cube {
    bits: u8,
}

impl Cube {
    fn index(self, [r, g, b]: Rgb) -> usize {
        (usize::from(r) << (2 * self.bits)) | (usize::from(g) << self.bits) | usize::from(b)
    }

    fn bin(self, rgb: Rgb) -> usize {
        self.index(rgb.map(|v| v >> (8 - self.bits)))
    }
}

// A region of the RGB cube, in histogram coordinates.
struct Region {
    lo: Rgb,
    hi: Rgb,
    color: Rgb,
    axis: usize,
    score: u64,
}

impl Region {
    fn new(cube: Cube, lo: Rgb, hi: Rgb, histogram: &[Bin]) -> Self {
        let mut min = hi;
        let mut max = lo;
        let mut total = Bin::default();
        for r in lo[0]..=hi[0] {
            for g in lo[1]..=hi[1] {
                for b in lo[2]..=hi[2] {
                    let coord = [r, g, b];
                    let bin = histogram[cube.index(coord)];
                    if bin.count != 0 {
                        total.count += bin.count;
                        for c in 0..3 {
                            total.sum[c] += bin.sum[c];
                            min[c] = min[c].min(coord[c]);
                            max[c] = max[c].max(coord[c]);
                        }
                    }
                }
            }
        }
        let spans = std::array::from_fn::<_, 3, _>(|c| max[c] - min[c]);
        let axis = (0..3).max_by_key(|&c| spans[c]).unwrap_or(0);
        let score = total.count * u64::from(spans[axis]).pow(2);
        let color = total
            .sum
            .map(|sum| ((sum + total.count / 2) / total.count) as u8);
        Self {
            lo: min,
            hi: max,
            color,
            axis,
            score,
        }
    }
}

// Split the most populated, wide regions first. Trimming to occupied bounds
// after every split guarantees two nonempty halves. Use full-precision samples
// for the representative colors, even though the inverse map uses fewer bits.
fn quantize(rgba: &[u8], width: usize, indices: &mut Vec<u16>) -> Vec<Rgb> {
    let cube = Cube {
        bits: if rgba.len() / 4 < 128 * 128 { 4 } else { 5 },
    };
    let mut histogram = vec![Bin::default(); 1 << (3 * cube.bits)];
    for &[r, g, b, a] in rgba.as_chunks::<4>().0 {
        if a < 128 {
            continue;
        }
        let bin = &mut histogram[cube.bin([r, g, b])];
        bin.count += 1;
        bin.sum[0] += u64::from(r);
        bin.sum[1] += u64::from(g);
        bin.sum[2] += u64::from(b);
    }

    let mut regions = vec![Region::new(
        cube,
        [0; 3],
        [(1 << cube.bits) - 1; 3],
        &histogram,
    )];
    while regions.len() < COLORS {
        let Some((index, region)) = regions.iter().enumerate().max_by_key(|(_, r)| r.score) else {
            break;
        };
        if region.score == 0 {
            break;
        }
        let Region { lo, hi, axis, .. } = *region;
        let mut left = hi;
        let mut right = lo;
        left[axis] = (lo[axis] + hi[axis]) / 2;
        right[axis] = left[axis] + 1;
        regions[index] = Region::new(cube, lo, left, &histogram);
        regions.push(Region::new(cube, right, hi, &histogram));
    }

    let mut inverse = vec![TRANSPARENT; histogram.len()];
    for (id, region) in regions.iter().enumerate() {
        let Region { lo, hi, .. } = *region;
        for r in lo[0]..=hi[0] {
            for g in lo[1]..=hi[1] {
                let start = cube.index([r, g, lo[2]]);
                inverse[start..=start + usize::from(hi[2] - lo[2])].fill(id as u16);
            }
        }
    }
    let palette: Vec<_> = regions.into_iter().map(|r| r.color).collect();
    dither(cube, rgba, width, &palette, &inverse, indices);
    palette
}

// Ordered dithering softens bands in gradients without diffusing errors
// through transparent gaps or across edges. Vary all channels together by
// at most one histogram bin. Fade the offset near a palette color to keep
// flat areas flat, and fall back if it would leave the occupied regions.
fn dither(
    cube: Cube,
    rgba: &[u8],
    width: usize,
    palette: &[Rgb],
    inverse: &[u16],
    indices: &mut Vec<u16>,
) {
    const BAYER: [[i8; 4]; 4] = [
        [-8, 0, -6, 2],
        [4, -4, 6, -2],
        [-5, 3, -7, 1],
        [7, -1, 5, -3],
    ];
    for (y, row) in rgba.as_chunks::<4>().0.chunks(width).enumerate() {
        for (x, &[r, g, b, a]) in row.iter().enumerate() {
            if a < 128 {
                indices.push(TRANSPARENT);
                continue;
            }
            let base = inverse[cube.bin([r, g, b])];
            let [cr, cg, cb] = palette[usize::from(base)];
            let distance = r.abs_diff(cr).max(g.abs_diff(cg)).max(b.abs_diff(cb));
            let offset = BAYER[y % 4][x % 4] * (distance.min(4) as i8) / 4;
            let shifted = [r, g, b].map(|v| v.saturating_add_signed(offset));
            let candidate = inverse[cube.bin(shifted)];
            indices.push(if candidate == TRANSPARENT {
                base
            } else {
                candidate
            });
        }
    }
}

// Visit each column once. Keep only the columns with ink in each color
// plane. Reuse each plane's storage across bands.
fn draw_band(out: &mut String, planes: &mut [Vec<(usize, u8)>], band: &[u16], width: usize) {
    for x in 0..width {
        let mut bit = 1;
        for &id in band[x..].iter().step_by(width) {
            if id != TRANSPARENT {
                let plane = &mut planes[usize::from(id)];
                if let Some((last, mask)) = plane.last_mut()
                    && *last == x
                {
                    *mask |= bit;
                } else {
                    plane.push((x, bit));
                }
            }
            bit <<= 1;
        }
    }

    let mut has_ink = false;
    for (id, plane) in planes.iter_mut().enumerate() {
        if plane.is_empty() {
            continue;
        }
        if has_ink {
            out.push('$');
        }
        has_ink = true;
        out.push('#');
        decimal(out, id as u16);
        let mut x = 0;
        let mut iter = plane.iter().copied().peekable();
        while let Some((start, mask)) = iter.next() {
            if start != x {
                repeat(out, start - x, 0);
            }
            x = start + 1;
            while iter.next_if_eq(&(x, mask)).is_some() {
                x += 1;
            }
            repeat(out, x - start, mask);
        }
        plane.clear();
    }
    // A fully transparent image still needs a data byte to terminate the
    // raster dimensions before ST in readers such as libsixel.
    if !has_ink {
        out.push('?');
    }
}

// Run lengths dominate the output for noisy pictures. Avoid a format
// call for each run. At most five digits, including for a register id.
fn decimal(out: &mut String, n: u16) {
    if n >= 10 {
        decimal(out, n / 10);
    }
    out.push(char::from(b'0' + (n % 10) as u8));
}

fn repeat(out: &mut String, mut count: usize, mask: u8) {
    let ch = char::from(b'?' + mask);
    while count > 3 {
        let n = count.min(usize::from(u16::MAX));
        out.push('!');
        decimal(out, n as u16);
        out.push(ch);
        count -= n;
    }
    for _ in 0..count {
        out.push(ch);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transparent_gaps_and_empty_bands_preserve_pixel_positions() {
        let mut pixels = [[0, 255, 0, 127]; 6 * 13];
        let red = [255, 0, 0, 128];
        let blue = [0, 0, 255, 255];
        pixels[0] = red;
        pixels[5] = blue;
        pixels[3 * 6] = blue;
        pixels[5 * 6] = red;
        pixels[12 * 6 + 4] = red;

        // Red has bits 0 and 5, blue has bit 3 then bit 0 four blanks later.
        // After the empty band there's one red dot on the last scanline.
        assert_eq!(
            encode(pixels.as_flattened(), 6, 13).unwrap(),
            "\x1bP9;1;0q\"1;1;6;13#0;2;100;0;0#1;2;0;0;100#0`$#1G!4?@-?-#0!4?@\x1b\\"
        );
        assert_eq!(
            encode(&[0; 24], 6, 1).unwrap(),
            "\x1bP9;1;0q\"1;1;6;1?\x1b\\"
        );
    }

    #[test]
    fn invisible_colors_leave_all_256_registers_for_visible_pixels() {
        let mut rgba = vec![0, 255, 0, 0];
        for r in 0..=255 {
            rgba.extend([r, 0, 0, 255]);
        }
        let output = encode(&rgba, 257, 1).unwrap();
        assert!(output.contains("#255;2;100;0;0"));
        assert!(output.ends_with("$#255!256?@\x1b\\"));
    }

    #[test]
    fn richer_images_get_a_bounded_palette_adapted_to_their_colors() {
        let mut rgba = Vec::new();
        for r in 0..64 {
            for g in 0..64 {
                rgba.extend([r * 4, g * 4, (r + g) * 2, 255]);
            }
        }
        for repeats in [1, 4] {
            let mut image = rgba.repeat(repeats);
            let visible = image.len() / 4;
            image.extend([255, 0, 0, 0].repeat(64));
            let mut indices = Vec::new();
            let palette = quantize(&image, 64, &mut indices);
            assert!(palette.len() <= 256);
            assert_eq!(&indices[visible..], &[TRANSPARENT; 64]);
            let mut error = 0u64;
            for (src, &index) in image.as_chunks::<4>().0.iter().zip(&indices[..visible]) {
                for (a, b) in src.iter().zip(palette[usize::from(index)]) {
                    error += u64::from(a.abs_diff(b)).pow(2);
                }
            }
            // Root mean square error under 7 on the 8-bit channel scale.
            assert!(error < 7 * 7 * visible as u64 * 3);
        }
    }
}
