use smallvec::SmallVec;

use crate::render::layout::Rect;
use crate::widgets::ColumnWidth::{self, Fill, Fixed, Max, Min, Percent};

/// Resolve the table's premeasured columns once for both the header and the body.
pub(crate) fn resolve(widths: &[ColumnWidth], column_spacing: u16, area: Rect) -> Vec<Rect> {
    let gaps = widths
        .len()
        .saturating_sub(1)
        .saturating_mul(usize::from(column_spacing));
    let mut remaining = usize::from(area.width).saturating_sub(gaps) as f64;
    let mut sizes = SmallVec::<[f64; 16]>::from_elem(0.0, widths.len());
    let mut requests = SmallVec::<[_; 16]>::new();
    let mut fill_weight = 0.0;
    let mut minima = 0;

    // Satisfy stronger requests first. Percentages include the space occupied by gaps.
    for (i, &width) in widths.iter().enumerate() {
        let (priority, value) = match width {
            Min(n) => {
                minima += 1;
                (0, n)
            }
            Fixed(n) => (1, n),
            Percent(n) => (2, n),
            Max(n) => (3, n),
            Fill(n) => {
                fill_weight += f64::from(n);
                continue;
            }
        };
        requests.push((priority, value, i));
    }
    requests.sort_unstable();

    // Smallest first, so short columns can release their unused share to wider peers.
    for group in requests.chunk_by(|a, b| a.0 == b.0) {
        for (j, &(_, n, i)) in group.iter().enumerate() {
            let target = if matches!(widths[i], Percent(_)) {
                f64::from(area.width) * f64::from(n) / 100.0
            } else {
                f64::from(n)
            };
            sizes[i] = target.min(remaining / (group.len() - j) as f64);
            remaining -= sizes[i];
        }
    }

    // Min columns grow like Fill(1) as soon as the spare width can bring
    // all smaller flexible columns up to their minimum.
    if remaining > 0.0 {
        let equal_fills = minima == 0 && fill_weight == 0.0;
        if equal_fills {
            fill_weight = (widths.len() - requests.len()) as f64;
        }
        for &(_, _, i) in &requests[..minima] {
            if sizes[i] * fill_weight >= remaining {
                break;
            }
            remaining += sizes[i];
            fill_weight += 1.0;
        }
        if fill_weight > 0.0 {
            let share = remaining / fill_weight;
            for (size, width) in sizes.iter_mut().zip(widths) {
                match width {
                    Min(_) => *size = size.max(share),
                    Fill(_) if equal_fills => *size = share,
                    Fill(n) => *size = share * f64::from(*n),
                    _ => {}
                }
            }
        }
    }

    // Round cumulative edges at hundredth-cell precision. Advancing by the
    // integer gap from each rounded edge keeps spacing exact even at ties.
    let mut x = area.x;
    let mut edge = f64::from(x);
    sizes
        .into_iter()
        .map(|size| {
            edge += size;
            let rounded = ((edge * 100.0).round() / 100.0).round() as u16;
            let right = rounded.clamp(x, area.right());
            let rect = Rect::new(x, area.y, right - x, area.height);
            x = right.saturating_add(column_spacing).min(area.right());
            edge += f64::from(column_spacing);
            rect
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weighted_columns_share_space_with_auto_columns_and_round_edges_together() {
        let columns = [Fixed(4), Fill(2), Min(10)];
        let area = Rect::new(3, 5, 41, 2);
        assert_eq!(
            resolve(&columns, 1, area),
            [
                Rect::new(3, 5, 4, 2),
                Rect::new(8, 5, 23, 2),
                Rect::new(32, 5, 12, 2)
            ]
        );
        let narrow = Rect { width: 20, ..area };
        assert_eq!(resolve(&columns, 1, narrow)[2], Rect::new(13, 5, 10, 2));
    }
}
