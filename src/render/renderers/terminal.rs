use crate::utils::spans::is_printable_ascii;
use std::cell::RefCell;

use crate::render::primitives::{Block, Borders, Paragraph};
use crate::render::text::Line;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::app::copy_feedback::{CopyFeedbackRange, FeedbackFrame};
use crate::core::node::NodeId;
use crate::host::Hyperlink;
use crate::render::common::{
    CursorPlacement, DEFAULT_SCROLLBAR_THUMB, IntegratedScrollbarAppearance, ScrollbarAppearance,
    ScrollbarScrollState, calculate_visible_borders, integrated_vscrollbar_track_char,
    is_cursor_visible, render_integrated_scrollbar, render_vscrollbar,
    resolve_scrollbar_thumb_style, style_paints_bg, to_buffer_rect, to_cell_color, to_cell_style,
    to_paint_span,
};
use crate::render::decorations;
use crate::render::tree::{
    FrameIntegratedVTrack, RenderOffset, RenderState, ancestor_frame_integrated_vtrack,
    apply_copy_feedback_to_selection_style,
};
use crate::style::resolve::{
    resolve_base_style, resolve_focus_style_defaults, resolve_scrollbar_theme,
};
use crate::style::{Rect, ScrollbarVariant, Span, Style, Theme, ThemeRole, resolve_slot};
use crate::utils::GridSelection;
use crate::utils::scrollbar::ScrollbarMetricsCache;
use crate::utils::spans::restyle_columns;
#[cfg(feature = "terminal-images")]
use crate::widgets::TerminalImageCrop;
use crate::widgets::internal::terminal_content_layout;

fn clip_spans_no_ellipsis<'a>(
    mut spans: Vec<crate::render::text::Span<'a>>,
    max_width: u16,
) -> Vec<crate::render::text::Span<'a>> {
    let mut used = 0u16;
    spans.retain_mut(|span| {
        if used >= max_width {
            return false;
        }
        let mut end = 0;
        for grapheme in span.content.graphemes(true) {
            let width = if grapheme.chars().all(char::is_control) {
                0
            } else {
                UnicodeWidthStr::width(grapheme).min(u16::MAX as usize) as u16
            };
            let next = used.saturating_add(width);
            if next > max_width {
                // A later span can still fit in the column left by a partial wide glyph.
                break;
            }
            used = next;
            end += grapheme.len();
        }
        if end == 0 {
            return false;
        }
        if end < span.content.len() {
            match &mut span.content {
                std::borrow::Cow::Borrowed(text) => *text = &text[..end],
                std::borrow::Cow::Owned(text) => text.truncate(end),
            }
        }
        true
    });
    spans
}

/// Paint the child program's image z planes after drawing its text.
///
/// A placement carries the rect it would occupy in full, even when most of that rect is off the
/// pane, so the pixels are cropped to what is actually visible rather than squashed into it. That
/// is what makes an image scroll: each row that leaves the content rect takes a strip of source
/// pixels with it, and the rest keeps its scale.
#[cfg(feature = "terminal-images")]
fn render_terminal_images(
    f: &mut crate::render::Frame<'_>,
    owner: NodeId,
    node: &crate::widgets::internal::TerminalNode,
    content_rect: Rect,
    effective: crate::render::layout::Rect,
    paint: &mut crate::render::renderers::image::ImagePaintState,
) {
    // Streamed video stacks each frame over the last; only the newest reaches the host.
    let placements = crate::widgets::unoccluded_terminal_images(&node.images);
    if crate::render::renderers::image::record_terminal_images(
        f,
        owner,
        &placements,
        content_rect,
        effective,
        paint,
    ) {
        return;
    }
    if crate::render::renderers::image::render_native_terminal_images(
        &placements,
        content_rect,
        effective,
        paint,
    ) {
        return;
    }

    let lifetime = node
        .images
        .first()
        .and_then(|image| image.image.image_lifetime());
    let images =
        crate::widgets::composite_terminal_images(&placements, content_rect.w, content_rect.h);
    let render = crate::render::renderers::image::TerminalImageRender {
        alive: lifetime,
        use_placements: crate::widgets::terminal_images_use_placements(
            &images,
            crate::backend::image_support::host_is_behind_tmux(),
        ),
    };
    let visible: Vec<_> = images
        .iter()
        .filter_map(|placement| {
            visible_terminal_image(placement, content_rect, effective)
                .map(|(origin, area)| (placement, origin, area))
        })
        .collect();
    // Cropped placements of one source share its upload only when there are several of them.
    let mut crops = std::collections::HashMap::<(u64, u32, i32), usize>::new();
    for (placement, _, _) in &visible {
        if placement.source_crop.is_some() {
            *crops.entry(crop_source_key(placement)).or_default() += 1;
        }
    }
    for (placement, origin, area) in visible {
        let shared = crops
            .get(&crop_source_key(placement))
            .is_some_and(|count| *count > 1);
        draw_composed_terminal_image(f, placement, origin, area, render.clone(), shared, paint);
    }
}

#[cfg(feature = "terminal-images")]
fn visible_terminal_image(
    placement: &crate::widgets::TerminalImagePlacement,
    content_rect: Rect,
    effective: crate::render::layout::Rect,
) -> Option<((i32, i32), crate::render::layout::Rect)> {
    let clip_left = i32::from(effective.x);
    let clip_top = i32::from(effective.y);
    let clip_right = clip_left + i32::from(effective.width);
    let clip_bottom = clip_top + i32::from(effective.height);
    let left = i32::from(content_rect.x) + placement.col;
    let top = i32::from(content_rect.y) + placement.row;
    let cols = i32::from(placement.cols);
    let rows = i32::from(placement.rows);
    if cols <= 0 || rows <= 0 {
        return None;
    }

    let vis_left = left.max(clip_left);
    let vis_top = top.max(clip_top);
    let vis_right = (left + cols).min(clip_right);
    let vis_bottom = (top + rows).min(clip_bottom);
    if vis_right <= vis_left || vis_bottom <= vis_top {
        return None;
    }

    let area = crate::render::layout::Rect {
        x: vis_left as u16,
        y: vis_top as u16,
        width: (vis_right - vis_left) as u16,
        height: (vis_bottom - vis_top) as u16,
    };
    Some(((left, top), area))
}

/// Cropped placements with this key can share one upload of their whole source.
#[cfg(feature = "terminal-images")]
fn crop_source_key(placement: &crate::widgets::TerminalImagePlacement) -> (u64, u32, i32) {
    (
        placement.image.stream_namespace(),
        placement.image_id,
        placement.z,
    )
}

/// Whether to place a crop from an upload of its whole source rather than encoding the crop.
///
/// Several crops of one source share that upload. A lone crop shares it only when the source is
/// not much larger than the crop; otherwise uploading the whole source is the larger cost.
#[cfg(feature = "terminal-images")]
fn share_whole_source(
    crop: TerminalImageCrop,
    source: (u32, u32),
    shared_with_other_crops: bool,
) -> bool {
    const MAX_LONE_CROP_OVERHEAD: u64 = 4;
    shared_with_other_crops
        || u64::from(source.0) * u64::from(source.1)
            <= MAX_LONE_CROP_OVERHEAD * u64::from(crop.width) * u64::from(crop.height)
}

#[cfg(feature = "terminal-images")]
fn draw_composed_terminal_image(
    f: &mut crate::render::Frame<'_>,
    placement: &crate::widgets::TerminalImagePlacement,
    (left, top): (i32, i32),
    area: crate::render::layout::Rect,
    render: crate::render::renderers::image::TerminalImageRender,
    shared_with_other_crops: bool,
    paint: &mut crate::render::renderers::image::ImagePaintState,
) {
    use crate::render::renderers::image::draw_encoded_image;
    use crate::widgets::crop_for_visible_cells;
    use std::sync::Arc;
    // Asked before the decode, because everything below it - decode, encode, the copy into
    // shared memory - is work for a picture a later layer is going to cover completely.
    if paint.area_fully_occluded(area) {
        return;
    }

    // Cell-aligned immutable files can go straight to a local host, including clipped
    // panes. Composition, captures and dimming keep the ordinary pixel path below.
    let full_crop = TerminalImageCrop {
        x: 0,
        y: 0,
        width: placement.image.width(),
        height: placement.image.height(),
    };
    if crate::render::renderers::image::draw_file_terminal_image(
        f,
        placement,
        (left, top),
        area,
        placement_stream_hash(
            placement.image.stream_namespace(),
            placement.image_id,
            full_crop,
        ),
        placement_source_hash(
            placement.image.stream_namespace(),
            placement.image_id,
            placement.image.source_hash(),
            full_crop,
        ),
        render.clone(),
        paint,
    ) {
        return;
    }

    // A payload whose decode was deferred is decoded here, on the first frame that draws it.
    // `None` means it did not decode at all, which leaves nothing to paint.
    let Some(pixels) = placement.image.pixels() else {
        return;
    };

    // Crops of one source, such as a per-cell sender's cells, share one upload of the source.
    if let Some(source) = placement.source_crop
        && share_whole_source(
            source,
            (pixels.width(), pixels.height()),
            shared_with_other_crops,
        )
        && crate::render::renderers::image::draw_encoded_region(
            f,
            area,
            (left, top),
            shared_source_stream_hash(
                placement.image.stream_namespace(),
                placement.image_id,
                placement.z,
            ),
            placement_source_hash(
                placement.image.stream_namespace(),
                placement.image_id,
                placement.image.source_hash(),
                full_crop,
            ),
            placement.z,
            render.clone(),
            crate::render::renderers::image::PlacedRegion {
                crop: source,
                cells: (placement.cols, placement.rows),
            },
            paint,
            pixels,
        )
        .is_some()
    {
        return;
    }
    let source = placement.source_crop.unwrap_or(TerminalImageCrop {
        x: 0,
        y: 0,
        width: pixels.width(),
        height: pixels.height(),
    });
    let Some(crop) = crop_for_visible_cells(
        source,
        (u32::from(placement.cols), u32::from(placement.rows)),
        (
            (i32::from(area.x) - left) as u32,
            (i32::from(area.y) - top) as u32,
            u32::from(area.width),
            u32::from(area.height),
        ),
    ) else {
        return;
    };

    let whole = crop.x == 0
        && crop.y == 0
        && crop.width == pixels.width()
        && crop.height == pixels.height();

    draw_encoded_image(
        f,
        area,
        placement_stream_hash(placement.image.stream_namespace(), placement.image_id, crop),
        placement_source_hash(
            placement.image.stream_namespace(),
            placement.image_id,
            placement.image.source_hash(),
            crop,
        ),
        placement.z,
        render,
        paint,
        || {
            if whole {
                Arc::clone(pixels)
            } else {
                Arc::new(pixels.crop_imm(crop.x, crop.y, crop.width, crop.height))
            }
        },
    );
}

/// Stable identity of one terminal placement while its pixels change.
#[cfg(feature = "terminal-images")]
fn placement_stream_hash(stream_namespace: u64, image_id: u32, crop: TerminalImageCrop) -> u64 {
    use std::hash::{Hash as _, Hasher as _};

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    stream_namespace.hash(&mut hasher);
    image_id.hash(&mut hasher);
    (crop.x, crop.y, crop.width, crop.height).hash(&mut hasher);
    hasher.finish()
}

/// Stable identity of a whole source shared by its cropped placements in one z plane.
///
/// It is distinct from the source's own whole-image stream, which can be on screen at the same
/// time at a different size: one host image id cannot hold both encodes.
#[cfg(feature = "terminal-images")]
fn shared_source_stream_hash(stream_namespace: u64, image_id: u32, z: i32) -> u64 {
    use std::hash::{Hash as _, Hasher as _};

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    b"shared-crop-source".hash(&mut hasher);
    stream_namespace.hash(&mut hasher);
    image_id.hash(&mut hasher);
    z.hash(&mut hasher);
    hasher.finish()
}

/// The identity an encoded placement caches under: which pixels, which part, and which screen.
///
/// The crop is in there so two crops of one image cache separately. The *image id* is in there for
/// a subtler reason: a host drawing through Kitty identifies a placement by the id of its encoding,
/// so two placements sharing one encoding are one placement to it. Keying on the pixels alone would
/// hand two copies of the same picture a single id, and the host would draw one of them and drop
/// the other - which looks exactly like images vanishing as new ones arrive. The namespace keeps
/// child image ids separate across terminal screens.
#[cfg(feature = "terminal-images")]
fn placement_source_hash(
    stream_namespace: u64,
    image_id: u32,
    source_hash: u64,
    crop: TerminalImageCrop,
) -> u64 {
    use std::hash::{Hash as _, Hasher as _};

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    stream_namespace.hash(&mut hasher);
    image_id.hash(&mut hasher);
    source_hash.hash(&mut hasher);
    (crop.x, crop.y, crop.width, crop.height).hash(&mut hasher);
    hasher.finish()
}

pub(crate) struct TerminalRenderCtx<'a> {
    pub is_focused: bool,
    pub is_hovered: bool,
    pub blink_visible: bool,
    pub clip_rect: Option<Rect>,
    pub caret: CursorPlacement<'a>,
    pub parent_integrated_v: Option<FrameIntegratedVTrack>,
    pub metrics_cache: Option<&'a RefCell<ScrollbarMetricsCache>>,
    pub node_theme: &'a Theme,
    pub selection_style: Style,
    /// Range painted with `selection_style` for a copy flash that carries its own
    /// range, so the flash stays visible after the node's selection is cleared.
    pub flash_range: Option<CopyFeedbackRange>,
    /// A positional copy effect, styled cell by cell over the selection. `selection_style` is the
    /// plain selection while it runs.
    pub scan: Option<FeedbackFrame>,
    /// The terminal's own node, which its links belong to.
    pub pane: NodeId,
    #[cfg(feature = "terminal-images")]
    pub images: &'a mut crate::render::renderers::image::ImagePaintState,
}

/// Everything one terminal row needs in order to be painted, so the full and partial paths share
/// the row-to-spans conversion rather than each having their own copy of it.
struct TerminalRowPaint<'a> {
    /// Only a new scroll surface has the same known blank under every cell.
    blank: Option<&'a crate::render::buffer::Cell>,
    node: &'a crate::widgets::internal::TerminalNode,
    flash_range: &'a Option<CopyFeedbackRange>,
    scan: Option<FeedbackFrame>,
    paint_selection: &'a Option<GridSelection>,
    link_hover_style: Style,
    selection_style: Style,
    content_style: Style,
    content_w: u16,
    pane: NodeId,
}

impl TerminalRowPaint<'_> {
    fn hyperlink(&self, uri: std::sync::Arc<str>) -> Hyperlink {
        // A recycled node index represents a different link owner.
        let scope = (u64::from(self.pane.generation) << 32) | u64::from(self.pane.index);
        Hyperlink::new(scope, uri)
    }
}

/// Paint `rows` of terminal content into `area`, which is the region those rows occupy.
///
/// The caller owns the mapping from content rows to screen rows, because the full path wants the
/// whole clipped region covered - including any part of it past the end of the content, which must
/// still be painted blank rather than left showing whatever was underneath - while a partial
/// repaint wants exactly the rows it names and nothing else.
fn paint_terminal_rows(
    buf: &mut crate::render::buffer::Buffer,
    paint: &TerminalRowPaint<'_>,
    rows: std::ops::Range<usize>,
    area: crate::render::layout::Rect,
    dx: u16,
    clear: Option<crate::render::style::Style>,
) {
    if rows.is_empty() || area.height == 0 {
        return;
    }
    let TerminalRowPaint {
        node,
        flash_range,
        scan,
        paint_selection,
        link_hover_style,
        selection_style,
        content_w,
        ..
    } = *paint;
    // `Paragraph` clips its area to the buffer before placing anything, which moves where a row
    // starts when the area hangs off the buffer's left or top. Rows are placed the same way here.
    let area = area.intersection(buf.area());
    if area.is_empty() {
        return;
    }
    // A few inks commonly recur on every row. Keep borrowed keys local to
    // this paint so theme, focus and animation changes always take effect.
    let mut recent = [None; 4];
    let mut slot = 0;
    for (index, row) in rows.enumerate() {
        let Ok(index) = u16::try_from(index) else {
            break;
        };
        if index >= area.height {
            break;
        }
        let row_area = crate::render::layout::Rect {
            y: area.y + index,
            height: 1,
            ..area
        };
        // A copy flash may carry an older snapshot, which must keep its own text.
        let flash_snapshot = flash_range.as_ref().and_then(|range| range.line(row));
        let positioned = node
            .screen
            .as_ref()
            .filter(|screen| flash_snapshot.is_none() && screen.uses_cell_layout(row));
        if positioned.is_none()
            && flash_range.is_none()
            && node.link_hover.is_none()
            && paint_selection.is_none()
            && let Some(line) = node.lines.get(row)
        {
            let spans = line.iter().map(|span| {
                let style = match recent.iter().flatten().find(|(key, _)| *key == &span.style) {
                    Some((_, style)) => *style,
                    None => {
                        let style = to_cell_style(paint.content_style.patch(span.style));
                        recent[slot] = Some((&span.style, style));
                        slot = (slot + 1) % recent.len();
                        style
                    }
                };
                crate::render::text::Span::styled(span.content.as_ref(), style)
            });
            if dx == 0 && spans_are_printable_ascii(line) {
                if let Some(base) = clear {
                    debug_assert!(row_area.width <= content_w);
                    buf.replace_ascii_row(row_area, base, spans);
                } else {
                    paint_ascii_row(buf, spans, row_area, content_w, paint.blank);
                }
            } else {
                if let Some(base) = clear {
                    buf.clear_styled(row_area, base);
                }
                let width = if dx == 0
                    && row_area.width < content_w
                    && crate::widgets::internal::TerminalNode::narrow_line_width(line).is_some()
                {
                    row_area.width
                } else {
                    content_w
                };
                paint_terminal_row(buf, spans, row_area, width, dx);
            }
            paint_row_extras(buf, paint, row, row_area, dx);
            continue;
        }
        if let Some(base) = clear {
            buf.clear_styled(row_area, base);
        }
        if let Some(screen) = positioned
            && screen.visit_cell_row(
                row,
                &node.decorations,
                terminal_cell_writer(buf, paint, row, row_area, dx),
            )
        {
            paint_row_extras(buf, paint, row, row_area, dx);
            continue;
        }
        let source = match flash_range.as_ref() {
            Some(range) if range.selection.columns_for_row(row, 0).is_some() => range.line(row),
            _ => node.lines.get(row).map(Vec::as_slice),
        };
        let mut ranges: Vec<(std::ops::Range<usize>, Style)> = node
            .link_hover
            .iter()
            .flat_map(|hover| hover.spans.iter().filter(|span| span.row == row))
            .map(|span| (span.start_col..span.end_col, link_hover_style))
            .collect();
        let hovered = !ranges.is_empty();
        let scanned = match (scan, paint_selection, source) {
            (Some(scan), Some(selection), Some(line)) => {
                let scan_ranges =
                    scan_ranges(scan, selection, row, line, content_w, selection_style);
                let scanned = !scan_ranges.is_empty();
                ranges.extend(scan_ranges);
                scanned
            }
            _ => false,
        };
        let restyled = source
            .filter(|_| hovered || scanned)
            .map(|line| restyle_columns(line, &ranges));
        // A scanned row already carries its selection styles, cell by cell.
        if let Some(line) = restyled.as_deref().or(source) {
            let selection = if scanned {
                None
            } else {
                paint_selection.as_ref()
            };
            paint_terminal_spans(buf, paint, row, row_area, dx, line, selection);
        }
        if flash_snapshot.is_none() {
            paint_row_extras(buf, paint, row, row_area, dx);
        }
    }
}

/// Give the cells of one painted row what the program asked of them and a style cannot say: the
/// underline's shape and color, and the link they belong to.
fn paint_row_extras(
    buf: &mut crate::render::buffer::Buffer,
    paint: &TerminalRowPaint<'_>,
    row: usize,
    area: crate::render::layout::Rect,
    dx: u16,
) {
    let columns = |start: usize, end: usize| {
        let right = usize::from(dx.saturating_add(area.width).min(paint.content_w));
        let start = start.max(usize::from(dx)).min(right);
        let end = end.max(start).min(right);
        let x = |column: usize| area.x + (column - usize::from(dx)) as u16;
        if start < end { x(start)..x(end) } else { 0..0 }
    };
    let underlines = &paint.node.underlines;
    for underline in underlines
        .iter()
        .skip(underlines.partition_point(|underline| underline.row < row))
        .take_while(|underline| underline.row == row)
    {
        decorations::underline(
            buf,
            area.y,
            columns(underline.start_col, underline.end_col),
            underline.style,
            underline.color.map(to_cell_color),
        );
    }
    let links = &paint.node.hyperlinks;
    for link in links.iter().filter(|link| link.row == row) {
        decorations::link(
            buf,
            area.y,
            columns(link.start_col, link.end_col),
            paint.hyperlink(link.uri.clone()),
        );
    }
}

fn terminal_cell_writer<'a>(
    buf: &'a mut crate::render::buffer::Buffer,
    paint: &'a TerminalRowPaint<'_>,
    row: usize,
    area: crate::render::layout::Rect,
    dx: u16,
) -> impl FnMut(u16, u16, &str, Style) + 'a {
    let selection = paint
        .paint_selection
        .as_ref()
        .and_then(|selection| selection.columns_for_row(row, usize::from(paint.content_w)));
    let right = dx.saturating_add(area.width.min(paint.content_w));
    // The resolved style is constant across equal spans in this row unless
    // selection or link feedback changes it by column.
    let uniform = selection.is_none() && paint.node.link_hover.is_none();
    let mut previous = None;
    move |col, width, text, style| {
        let end = col.saturating_add(width);
        let start = col.max(dx);
        let stop = end.min(right);
        if start >= stop {
            return;
        }
        let resolved = if let Some((last, resolved)) = previous
            && style == last
        {
            resolved
        } else {
            let resolved =
                to_cell_style(terminal_cell_style(paint, row, col, end, style, selection));
            if uniform {
                previous = Some((style, resolved));
            }
            resolved
        };
        if start != col || stop != end {
            for x in start..stop {
                let cell = &mut buf[(area.x + x - dx, area.y)];
                cell.reset();
                cell.set_style(resolved);
            }
            return;
        }
        let x = area.x + col - dx;
        let symbol = cell_symbol_for_width(text, width);
        buf.put(x, area.y, &symbol, width, resolved);
        // Keep the pane's selection and underline on each covered column.
        for offset in 1..width {
            buf[(x + offset, area.y)].set_style(resolved);
        }
    }
}

fn terminal_cell_style(
    paint: &TerminalRowPaint<'_>,
    row: usize,
    col: u16,
    end: u16,
    base: Style,
    selection: Option<(usize, usize)>,
) -> Style {
    let mut style = paint.content_style.patch(base);
    if paint.node.link_hover.as_ref().is_some_and(|hover| {
        hover.spans.iter().any(|range| {
            range.row == row
                && range.start_col < usize::from(end)
                && range.end_col > usize::from(col)
        })
    }) {
        style = style.patch(paint.link_hover_style);
    }
    if selection.is_some_and(|(start, stop)| start < usize::from(end) && stop > usize::from(col)) {
        style = style.patch(paint.selection_style);
        if let Some(scan) = paint.scan {
            let position = (f32::from(col) + 0.5) / f32::from(paint.content_w).max(1.0);
            if let Some(feedback) = scan.style_at(Some(position)) {
                style = style.patch(feedback);
            }
        }
    }
    style
}

/// A legacy one-column cell cannot display an emoji presentation that needs two columns.
/// Use its text presentation, keeping the original cluster in the screen for copying/export.
fn cell_symbol_for_width(text: &str, width: u16) -> std::borrow::Cow<'_, str> {
    // Legacy emulators keep a ZWJ on the preceding cell instead of forming one cluster.
    // Do not leave an unfinished join across the cursor move to the next cell: host shaping
    // can join it to text at another position, even across pane borders.
    let text = text.trim_end_matches('\u{200d}');
    if text.is_empty() || text.chars().any(char::is_control) {
        return " ".into();
    }
    if width == 1 && UnicodeWidthStr::width(text) > 1 {
        let narrow = text.replace('\u{fe0f}', "");
        if UnicodeWidthStr::width(narrow.as_str()) <= 1 {
            return narrow.into();
        }
        return "�".into();
    }
    text.into()
}

/// Stream already validated ASCII spans into the clipped row without a temporary line.
fn paint_ascii_row<'a>(
    buf: &mut crate::render::buffer::Buffer,
    spans: impl IntoIterator<Item = crate::render::text::Span<'a>>,
    area: crate::render::layout::Rect,
    content_w: u16,
    blank: Option<&crate::render::buffer::Cell>,
) {
    let end = area.x + area.width.min(content_w);
    let mut x = area.x;
    for span in spans {
        if x == end {
            break;
        }
        let bytes = span.content.as_bytes();
        let count = bytes.len().min(usize::from(end - x));
        // Emulators pad rows to the viewport width. Skip that padding only
        // when styling it would leave the fresh surface unchanged. Advance
        // by the full run so later spans and link ranges keep their columns.
        let mut visible = &bytes[..count];
        if let Some(blank) = blank
            && visible.last() == Some(&b' ')
            && blank.clone().set_style(span.style) == blank
        {
            visible = visible.trim_ascii_end();
        }
        buf.put_run(
            x,
            area.y,
            crate::render::buffer::TextRun::Ascii(visible),
            span.style,
        );
        x += count as u16;
    }
}

/// Paint one row's spans into `row_area`, a one-row rect already inside `buf`.
///
/// When the whole content width is visible, the buffer can clip each span as it paints.
/// Like `clip_spans_no_ellipsis`, it leaves room for the next span if a wide cluster
/// doesn't fit. A narrower viewport or horizontal scroll needs the two clips in order.
fn paint_terminal_row<'a>(
    buf: &mut crate::render::buffer::Buffer,
    spans: impl IntoIterator<Item = crate::render::text::Span<'a>>,
    row_area: crate::render::layout::Rect,
    content_w: u16,
    dx: u16,
) {
    if dx == 0 && content_w <= row_area.width {
        let mut x = row_area.x;
        let end = x + content_w;
        for span in spans {
            if x == end {
                break;
            }
            let remaining = usize::from(end - x);
            if span.content.len() > remaining && is_printable_ascii(&span.content) {
                buf.put_run(
                    x,
                    row_area.y,
                    crate::render::buffer::TextRun::Ascii(&span.content.as_bytes()[..remaining]),
                    span.style,
                );
                break;
            }
            (x, _) = buf.set_span(x, row_area.y, &span, end - x);
        }
        return;
    }
    let spans: Vec<_> = spans.into_iter().collect();
    if dx == 0 && spans.iter().all(|span| is_printable_ascii(&span.content)) {
        paint_ascii_row(buf, spans, row_area, content_w, None);
        return;
    }
    let line = Line::from(clip_spans_no_ellipsis(spans, content_w));
    // `Buffer` rather than `Frame`: this is what `Widget::render` takes anyway, and a partial
    // repaint wants to paint a row into a buffer of its own rather than into the frame the
    // terminal is about to flush.
    crate::render::primitives::Widget::render(Paragraph::new(line).scroll((0, dx)), row_area, buf);
}

pub(crate) fn render_terminal(
    f: &mut crate::render::Frame<'_>,
    node: &crate::widgets::internal::TerminalNode,
    rect: Rect,
    rrect: crate::render::layout::Rect,
    ctx: TerminalRenderCtx<'_>,
) {
    let TerminalRenderCtx {
        is_focused,
        is_hovered,
        blink_visible,
        clip_rect,
        caret,
        parent_integrated_v,
        metrics_cache,
        node_theme,
        selection_style,
        flash_range,
        scan,
        pane,
        #[cfg(feature = "terminal-images")]
        images,
    } = ctx;
    let theme = node_theme;
    let style = resolve_base_style(theme, node.style);
    let hover_style = resolve_slot(theme, ThemeRole::Hover, &node.hover_style);
    let link_hover_style = resolve_slot(theme, ThemeRole::Hover, &node.link_hover_style);
    let focus_style = resolve_slot(theme, ThemeRole::Focus, &node.focus_style);
    let focus_content_style =
        resolve_focus_style_defaults(theme, node.focus_content_style, theme.terminal.focus);

    let mut content_style = style;
    let mut chrome_style = style;
    if is_hovered {
        content_style = content_style.patch(hover_style);
        chrome_style = chrome_style.patch(hover_style);
    }
    if is_focused {
        chrome_style = chrome_style.patch(focus_style);
        content_style = content_style.patch(focus_content_style);
    }

    // A preview has no 1:1 mapping to the selection in the live grid.
    let flash_range = flash_range.filter(|_| node.scale == 1.0);
    let scan = scan.filter(|_| node.scale == 1.0);
    let mut inner = rect;
    let paints_bg = style_paints_bg(chrome_style);
    let mut clear = paints_bg.then(|| to_cell_style(chrome_style));
    if node.border {
        let borders = calculate_visible_borders(rect, clip_rect);
        let mut block = Block::default().borders(borders, node.border_style);
        if let Some(style) = clear.take() {
            f.buffer_mut().clear_styled(rrect, style);
        } else {
            block = block.style(to_cell_style(chrome_style));
        }
        f.render_widget(block, rrect);

        if borders.contains(Borders::LEFT) {
            inner.x = inner.x.saturating_add(1);
            inner.w = inner.w.saturating_sub(1);
        }
        if borders.contains(Borders::RIGHT) {
            inner.w = inner.w.saturating_sub(1);
        }
        if borders.contains(Borders::TOP) {
            inner.y = inner.y.saturating_add(1);
            inner.h = inner.h.saturating_sub(1);
        }
        if borders.contains(Borders::BOTTOM) {
            inner.h = inner.h.saturating_sub(1);
        }
    }

    inner = inner.inset(node.padding);
    if inner.w == 0 || inner.h == 0 {
        if let Some(style) = clear {
            f.buffer_mut().clear_styled(rrect, style);
        }
        return;
    }

    let layout = terminal_content_layout(
        inner,
        node.border,
        node.scrollbar,
        node.scrollbar_variant,
        node.scrollbar_gap,
        node.total_scrollback_rows,
        parent_integrated_v.is_some(),
    );
    let content_rect = layout.content_rect;
    let scrollbar = layout.scrollbar_visible;
    let use_integrated = layout.scrollbar_integrated;
    let content_w = content_rect.w;

    let content_rrect = to_buffer_rect(content_rect);
    let effective = content_rrect.intersection(rrect);

    // When the content covers the entire pane, its rows can initialize their
    // own background. Keep the ordinary clear for clipped or restyled panes.
    if let Some(style) = clear
        && (content_rrect != rrect
            || content_rect.x < 0
            || content_rect.y < 0
            || node.selection.is_some()
            || node.link_hover.is_some()
            || flash_range.is_some())
    {
        f.buffer_mut().clear_styled(rrect, style);
        clear = None;
    }

    let projected = node
        .selection
        .as_ref()
        .filter(|_| node.scale == 1.0)
        .and_then(|sel| {
            crate::widgets::to_viewport(
                sel,
                node.scrollback_offset,
                node.total_scrollback_rows,
                content_rect.h as usize,
            )
        });

    let mut rendered_content = false;
    if content_rect.w > 0 && content_rect.h > 0 && effective.width > 0 && effective.height > 0 {
        #[cfg(feature = "terminal-images")]
        let presentation_visible = !images.area_fully_occluded(effective);
        #[cfg(not(feature = "terminal-images"))]
        let presentation_visible = true;
        if presentation_visible {
            crate::widgets::presentation::stage(node.presentation);
        }
        #[cfg(all(feature = "terminal-images", feature = "ui-snapshot-png"))]
        let preview = node.scale < 1.0
            && presentation_visible
            && crate::render::renderers::image::record_terminal_preview(
                f,
                pane,
                node,
                content_style,
                content_rect,
                effective,
                images,
            );
        #[cfg(not(all(feature = "terminal-images", feature = "ui-snapshot-png")))]
        let preview = false;

        if !preview {
            let dx = (effective.x as i32)
                .saturating_sub(content_rect.x as i32)
                .max(0) as u16;
            let dy = (effective.y as i32)
                .saturating_sub(content_rect.y as i32)
                .max(0) as u16;

            // An explicit flash range wins: the caller copied that range and has already
            // dropped its selection, so there is nothing else left to draw the flash on.
            let flash_selection = flash_range.as_ref().map(|range| range.selection.clone());
            let paint_selection = match &flash_selection {
                Some(_) => &flash_selection,
                None => &projected,
            };
            let paint = TerminalRowPaint {
                blank: None,
                node,
                flash_range: &flash_range,
                scan,
                paint_selection,
                link_hover_style,
                selection_style,
                content_style,
                content_w,
                pane,
            };
            // Only the rows `effective` can actually show: `Paragraph` used to be handed every content
            // row and told to skip `dy` of them, which built lines nothing would draw. `effective`
            // still covers the whole clipped region, so rows past the end of the content stay blank.
            let top = if node.scale < 1.0 {
                usize::from(node.cursor_row.saturating_sub(content_rect.h / 2))
                    .min(node.lines.len().saturating_sub(usize::from(content_rect.h)))
            } else {
                0
            };
            let first_row = top + usize::from(dy);
            let last_row =
                (first_row + usize::from(effective.height)).min(top + usize::from(content_rect.h));
            let buf = if clear.is_some() {
                f.replacing(effective)
            } else {
                f.buffer_mut()
            };
            paint_terminal_rows(buf, &paint, first_row..last_row, effective, dx, clear);
            rendered_content = true;

            #[cfg(feature = "terminal-images")]
            if node.scale == 1.0 {
                render_terminal_images(f, pane, node, content_rect, effective, images);
            }
        }
    }

    // Render vertical scrollbar when scrollback is available.
    if scrollbar {
        let total = node.viewport_rows + node.total_scrollback_rows;
        let visible = node.viewport_rows;

        // Map vt100 scrollback (0 = bottom) to standard offset (0 = top).
        let std_offset = node
            .total_scrollback_rows
            .saturating_sub(node.scrollback_offset);

        let thumb = node.scrollbar_thumb.unwrap_or(DEFAULT_SCROLLBAR_THUMB);
        let (thumb_style, thumb_focus_style, track_style) = resolve_scrollbar_theme(
            theme,
            node.scrollbar_thumb_style,
            node.scrollbar_thumb_focus_style,
            node.scrollbar_track_style,
        );
        let mut thumb_style =
            resolve_scrollbar_thumb_style(is_focused, thumb_style, thumb_focus_style);
        if !is_focused && node.scrollbar_thumb_style.is_none() {
            thumb_style = thumb_style.dim();
        }

        if use_integrated {
            let sb_x = parent_integrated_v
                .map(|p| p.track_x)
                .unwrap_or_else(|| rect.x.saturating_add(rect.w.saturating_sub(1) as i16));
            let sb_rect = Rect {
                x: sb_x,
                y: inner.y,
                w: 1,
                h: inner.h,
            };

            let b_style = parent_integrated_v
                .map(|p| p.border_style_fallback)
                .unwrap_or(node.border_style);
            let track_glyph = parent_integrated_v.and_then(|p| p.track_glyph);
            let mut track_scratch = [0u8; 4];
            let border_char =
                integrated_vscrollbar_track_char(track_glyph, b_style, &mut track_scratch);
            let integrated_base_style = parent_integrated_v
                .map(|p| p.track_style)
                .unwrap_or(selection_style);

            render_integrated_scrollbar(
                f,
                sb_rect,
                ScrollbarScrollState {
                    offset: std_offset,
                    visible,
                    total,
                },
                IntegratedScrollbarAppearance {
                    thumb_char: thumb,
                    border_char,
                    base_style: integrated_base_style,
                    thumb_style,
                    track_style,
                    clip_rect: None,
                    metrics_cache,
                },
            );
        } else {
            let sb_rect = Rect {
                x: inner
                    .x
                    .saturating_add(inner.w.saturating_sub(1) as i16)
                    .max(0),
                y: inner.y,
                w: 1,
                h: inner.h,
            };

            let clip_rrect = clip_rect.map(to_buffer_rect);
            render_vscrollbar(
                f,
                sb_rect,
                ScrollbarScrollState {
                    offset: std_offset,
                    visible,
                    total,
                },
                ScrollbarAppearance {
                    thumb_char: thumb,
                    thumb_style,
                    track_style,
                    clip_rect: clip_rrect,
                    metrics_cache,
                },
            );
        }
    }

    // Use the real hardware cursor (like Input/TextArea) instead of a
    // software REVERSED-cell cursor. TerminalManager applies the child's
    // DECSCUSR shape as a steady hardware cursor; the framework blink timer
    // drives blinking here, but only when the child asked for a blinking
    // cursor. A steady cursor stays lit so the child's request is honored.
    //
    // Scrolled back, the child's cursor shows while its row is in view, at the row the snapshot
    // placed it for its own offset, so not while a pending scroll shows another one. A selection
    // hides it. An app-placed caret (`cursor_override`) is already in viewport
    // coordinates and is the cursor of whatever the app drives over the content, such as a copy
    // mode's, which scrolls and selects by design.
    let has_selection = projected.as_ref().is_some_and(|sel| !sel.is_empty());
    let cursor_lit = !node.cursor_blinking || blink_visible;
    let app_placed = node.cursor_position_override.is_some();
    if rendered_content
        && node.scale == 1.0
        && is_focused
        && node.cursor_visible
        && cursor_lit
        && (app_placed
            || (node.scrollback_offset == node.snapshot_scrollback_offset && !has_selection))
    {
        let cursor_x = content_rect.x.saturating_add(node.cursor_col as i16);
        let cursor_y = content_rect.y.saturating_add(node.cursor_row as i16);
        if is_cursor_visible(cursor_x, cursor_y, content_rect, clip_rect) {
            caret.place(
                f,
                crate::render::layout::Position::new(cursor_x as u16, cursor_y as u16),
            );
        }
    }
}

/// The selection styles for one row while a positional copy effect runs: runs of neighbouring
/// cells that share a strength, each the plain selection with the effect merged on top.
///
/// A cell's place in the effect is how far across the selection its column falls, so every row
/// lights the same column at once and the sweep reads as one vertical line moving left to right.
/// A selection within one row spans its own columns; one over several rows spans the full content
/// width, which its middle rows cover.
fn scan_ranges(
    scan: FeedbackFrame,
    selection: &GridSelection,
    row: usize,
    line: &[Span],
    content_w: u16,
    selection_style: Style,
) -> Vec<(std::ops::Range<usize>, Style)> {
    let Some((col_start, col_end)) = selection_columns(selection, row, line) else {
        return Vec::new();
    };
    // Sweep across the whole content width rather than the selection's own, so the line moves at
    // one speed whatever was selected and lights the selected cells as it passes them.
    let span = f32::from(content_w).max(1.0);

    let mut ranges: Vec<(std::ops::Range<usize>, Style)> = Vec::new();
    for col in col_start..col_end {
        let position = (col as f32 + 0.5) / span;
        let style = scan
            .style_at(Some(position))
            .map_or(selection_style, |feedback| selection_style.patch(feedback));
        match ranges.last_mut() {
            Some((range, last)) if range.end == col && *last == style => range.end = col + 1,
            _ => ranges.push((col..col + 1, style)),
        }
    }
    ranges
}

/// Only selected rows before the endpoint extend to the end of their line.
/// Every other row, including a single-row selection, needs no width measurement.
fn selection_columns(
    selection: &GridSelection,
    row: usize,
    line: &[Span],
) -> Option<(usize, usize)> {
    let (start, end) = selection.normalized();
    let width = if (start.row..end.row).contains(&row) {
        crate::utils::spans::line_width(line)
    } else {
        0
    };
    selection
        .columns_for_row(row, width)
        .filter(|(start, end)| start < end)
}

fn paint_terminal_spans(
    buf: &mut crate::render::buffer::Buffer,
    paint: &TerminalRowPaint<'_>,
    row: usize,
    area: crate::render::layout::Rect,
    dx: u16,
    line: &[Span],
    selection: Option<&GridSelection>,
) {
    if let Some((start, end)) = selection.and_then(|s| selection_columns(s, row, line)) {
        let selected = apply_column_selection_to_spans(
            line,
            start,
            end,
            paint.selection_style,
            paint.content_style,
        );
        paint_terminal_row(buf, selected, area, paint.content_w, dx);
        return;
    }
    let plain = line
        .iter()
        .map(|span| to_paint_span(span, paint.content_style));
    if dx == 0 && spans_are_printable_ascii(line) {
        paint_ascii_row(buf, plain, area, paint.content_w, paint.blank);
    } else {
        paint_terminal_row(buf, plain, area, paint.content_w, dx);
    }
}

fn apply_column_selection_to_spans(
    spans: &[Span],
    col_start: usize,
    col_end: usize,
    selection_style: Style,
    base_style: Style,
) -> Vec<crate::render::text::Span<'_>> {
    if spans_are_printable_ascii(spans) {
        return select_ascii_columns(spans, col_start, col_end, selection_style, base_style);
    }
    select_columns_by_grapheme(spans, col_start, col_end, selection_style, base_style)
}

fn spans_are_printable_ascii(spans: &[Span]) -> bool {
    spans.iter().all(|span| is_printable_ascii(&span.content))
}

/// [`select_columns_by_grapheme`] for a row that is one cell per byte: each span splits at most
/// twice, at byte offsets, into borrowed pieces.
fn select_ascii_columns(
    spans: &[Span],
    col_start: usize,
    col_end: usize,
    selection_style: Style,
    base_style: Style,
) -> Vec<crate::render::text::Span<'_>> {
    let mut out = Vec::with_capacity(spans.len() + 2);
    let mut col = 0usize;
    for span in spans {
        let text: &str = &span.content;
        let span_style = base_style.patch(span.style);
        let plain = to_cell_style(span_style);
        let start = col_start.clamp(col, col + text.len()) - col;
        let end = col_end.clamp(col, col + text.len()) - col;
        if start > 0 {
            out.push(crate::render::text::Span::styled(&text[..start], plain));
        }
        if end > start {
            out.push(crate::render::text::Span::styled(
                &text[start..end],
                to_cell_style(span_style.patch(selection_style)),
            ));
        }
        if end.max(start) < text.len() {
            out.push(crate::render::text::Span::styled(
                &text[end.max(start)..],
                plain,
            ));
        }
        col += text.len();
    }
    out
}

fn select_columns_by_grapheme(
    spans: &[Span],
    col_start: usize,
    col_end: usize,
    selection_style: Style,
    base_style: Style,
) -> Vec<crate::render::text::Span<'_>> {
    let mut out = Vec::new();
    let mut col = 0usize;
    let mut run_text = String::new();
    let mut run_style: Option<crate::render::style::Style> = None;

    for span in spans {
        let span_style = base_style.patch(span.style);
        for grapheme in span.content.graphemes(true) {
            let w = if grapheme.chars().all(char::is_control) {
                0
            } else {
                UnicodeWidthStr::width(grapheme)
            };
            let selected = if w == 0 {
                col >= col_start && col < col_end
            } else {
                let cell_end = col.saturating_add(w);
                col < col_end && cell_end > col_start
            };
            let style = if selected {
                to_cell_style(span_style.patch(selection_style))
            } else {
                to_cell_style(span_style)
            };

            if run_style == Some(style) {
                run_text.push_str(grapheme);
            } else {
                if let Some(run_style) = run_style.take()
                    && !run_text.is_empty()
                {
                    out.push(crate::render::text::Span::styled(
                        std::mem::take(&mut run_text),
                        run_style,
                    ));
                }
                run_style = Some(style);
                run_text.push_str(grapheme);
            }

            if w > 0 {
                col = col.saturating_add(w);
            }
        }
    }

    if let Some(run_style) = run_style
        && !run_text.is_empty()
    {
        out.push(crate::render::text::Span::styled(run_text, run_style));
    }

    out
}

#[cfg(feature = "terminal")]
pub(crate) fn render_terminal_node(
    state: &mut RenderState<'_, '_, '_>,
    node: &crate::core::node::Node,
    term: &crate::widgets::internal::TerminalNode,
    rect: Rect,
    rrect: crate::render::layout::Rect,
    clip_bounds: Option<Rect>,
    render_offset: RenderOffset,
) {
    let node_id = node.id;
    let is_focused = Some(node_id) == state.ctx.focused;
    let is_hovered = Some(node_id) == state.ctx.hovered;

    let parent_integrated_v = if !term.border
        && term.scrollbar
        && matches!(term.scrollbar_variant, ScrollbarVariant::Integrated)
    {
        ancestor_frame_integrated_vtrack(state, node, render_offset)
    } else {
        None
    };

    let scrollbar_cache = &state.ctx.scrollbar_metrics_cache;
    let theme = node.active_theme();
    let plain_selection_style =
        resolve_slot(theme, ThemeRole::TextSelection, &term.selection_style);
    // A terminal is a grid, so it can place every cell within the selection and sweep a positional
    // effect across it. Anything else lands on the whole selection at once.
    let scan = state
        .ctx
        .copy_feedback
        .and_then(|feedback| feedback.frame(node_id))
        .filter(|frame| frame.is_positional());
    let selection_style = if scan.is_some() {
        plain_selection_style
    } else {
        apply_copy_feedback_to_selection_style(state.ctx, node_id, plain_selection_style)
    };
    let flash_range = state
        .ctx
        .copy_feedback
        .and_then(|feedback| feedback.active_range(node_id));
    #[cfg(feature = "terminal-images")]
    let image_occlusions_mark = if term.scale == 1.0
        && term.images.is_empty()
        && (state.images.host_cell().is_some() || state.images.capturing_images())
    {
        // An empty hosted pane can retire its last placement. Keep the owner
        // transaction, but there are no pixels to clip against later layers.
        // Native terminals still need a plan for future graphics-only updates.
        state.images.begin_owner(node_id, true);
        None
    } else {
        let mark =
            state
                .images
                .push_occlusions(crate::render::tree::terminal_image_layer_occlusions(
                    state.ctx.tree,
                    node_id,
                    state.content,
                ));
        // A layer inside an occlusion cannot paint over a visible image.
        let uncertain = crate::render::tree::terminal_uncertain_layers(
            state.ctx.tree,
            node_id,
            rrect.intersection(state.content),
            &state.images,
        );
        state.images.begin_owner(node_id, uncertain.is_empty());
        state.images.set_uncertain_layers(uncertain);
        Some(mark)
    };
    let f = &mut *state.f;
    render_terminal(
        f,
        term,
        rect,
        rrect,
        TerminalRenderCtx {
            is_focused,
            is_hovered,
            blink_visible: state.ctx.blink_visible,
            clip_rect: clip_bounds,
            caret: CursorPlacement::tracked(state.ctx.cursor_position, state.ctx.tree, node_id),
            parent_integrated_v,
            metrics_cache: Some(scrollbar_cache),
            node_theme: theme,
            selection_style,
            flash_range,
            scan,
            pane: node_id,
            #[cfg(feature = "terminal-images")]
            images: &mut state.images,
        },
    );
    #[cfg(feature = "terminal-images")]
    {
        if let Some(mark) = image_occlusions_mark {
            state.images.truncate_occlusions(mark);
        }
        state.images.end_owner();
    }
}

/// Paint only a live terminal's inner content grid plus any 1-row pixel-scroll overscan edge into
/// a dedicated scroll surface buffer (leaving borders and scrollbar stationary on surface 0).
#[cfg(feature = "terminal")]
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_terminal_content_only(
    state: &mut RenderState<'_, '_, '_>,
    node_id: NodeId,
    node: &crate::core::node::Node,
    term: &crate::widgets::internal::TerminalNode,
    local_bounds: Rect,
    local_area: crate::render::layout::Rect,
    extra_top: u16,
    extra_bottom: u16,
) {
    let is_focused = Some(node_id) == state.ctx.focused;
    let is_hovered = Some(node_id) == state.ctx.hovered;
    let theme = node.active_theme();

    let style = resolve_base_style(theme, term.style);
    let hover_style = resolve_slot(theme, ThemeRole::Hover, &term.hover_style);
    let link_hover_style = resolve_slot(theme, ThemeRole::Hover, &term.link_hover_style);
    let focus_content_style =
        resolve_focus_style_defaults(theme, term.focus_content_style, theme.terminal.focus);
    let mut content_style = style;
    if is_hovered {
        content_style = content_style.patch(hover_style);
    }
    if is_focused {
        content_style = content_style.patch(focus_content_style);
    }
    if style_paints_bg(content_style) {
        let bg = to_cell_style(content_style);
        for cell in state.f.buffer_mut().as_mut_slice() {
            cell.set_style(bg);
        }
    }

    let vp_h = local_bounds
        .h
        .saturating_sub(extra_top)
        .saturating_sub(extra_bottom);
    if local_area.width == 0 || vp_h == 0 {
        return;
    }

    let plain_selection_style =
        resolve_slot(theme, ThemeRole::TextSelection, &term.selection_style);
    let scan = state
        .ctx
        .copy_feedback
        .and_then(|feedback| feedback.frame(node_id))
        .filter(|frame| frame.is_positional());
    let selection_style = if scan.is_some() {
        plain_selection_style
    } else {
        apply_copy_feedback_to_selection_style(state.ctx, node_id, plain_selection_style)
    };
    let flash_range = state
        .ctx
        .copy_feedback
        .and_then(|feedback| feedback.active_range(node_id));

    let projected_main = term.selection.as_ref().and_then(|sel| {
        crate::widgets::to_viewport(
            sel,
            term.scrollback_offset,
            term.total_scrollback_rows,
            usize::from(vp_h),
        )
    });
    let flash_selection = flash_range.as_ref().map(|range| range.selection.clone());
    let paint_selection = match &flash_selection {
        Some(_) => &flash_selection,
        None => &projected_main,
    };

    crate::widgets::presentation::stage(term.presentation);

    let main_effective = crate::render::layout::Rect::new(0, extra_top, local_area.width, vp_h);
    let blank = state.f.buffer_mut()[(local_area.x, local_area.y)].clone();
    let paint = TerminalRowPaint {
        blank: Some(&blank),
        node: term,
        flash_range: &flash_range,
        scan,
        paint_selection,
        link_hover_style,
        selection_style,
        content_style,
        content_w: local_bounds.w,
        pane: node_id,
    };
    paint_terminal_rows(
        state.f.buffer_mut(),
        &paint,
        0..usize::from(vp_h),
        main_effective,
        0,
        None,
    );

    if let Some(screen) = term.screen.as_ref() {
        let projected_overscan = term.selection.as_ref().and_then(|sel| {
            crate::widgets::to_viewport(
                sel,
                term.scrollback_offset
                    .saturating_add(usize::from(extra_top)),
                term.total_scrollback_rows,
                usize::from(local_bounds.h),
            )
        });
        let overscan_paint = TerminalRowPaint {
            paint_selection: &projected_overscan,
            ..paint
        };
        if extra_top > 0
            && term.snapshot_scrollback_offset < term.total_scrollback_rows
            && let Some(overscan) =
                screen.snapshot_overscan_row(term.snapshot_scrollback_offset.saturating_add(1), 0)
        {
            paint_terminal_overscan_row(
                state.f.buffer_mut(),
                &overscan_paint,
                &overscan,
                0,
                crate::render::layout::Rect::new(0, 0, local_area.width, 1),
            );
        }
        if extra_bottom > 0
            && term.snapshot_scrollback_offset > 0
            && let Some(overscan) = screen.snapshot_overscan_row(
                term.snapshot_scrollback_offset.saturating_sub(1),
                usize::from(vp_h.saturating_sub(1)),
            )
        {
            let bottom_y = extra_top.saturating_add(vp_h);
            if bottom_y < local_area.height {
                paint_terminal_overscan_row(
                    state.f.buffer_mut(),
                    &overscan_paint,
                    &overscan,
                    usize::from(bottom_y),
                    crate::render::layout::Rect::new(0, bottom_y, local_area.width, 1),
                );
            }
        }

        #[cfg(feature = "terminal-images")]
        {
            let raw = screen.visible_images_overscan(
                term.snapshot_scrollback_offset,
                extra_top,
                extra_bottom,
            );
            let placements = crate::widgets::unoccluded_terminal_images(&raw);
            state.images.begin_owner(node_id, true);
            let _ = crate::render::renderers::image::record_terminal_images(
                state.f,
                node_id,
                &placements,
                local_bounds,
                local_area,
                &mut state.images,
            );
            state.images.end_owner();
        }
    }

    let has_selection = projected_main.as_ref().is_some_and(|sel| !sel.is_empty());
    let cursor_lit = !term.cursor_blinking || state.ctx.blink_visible;
    let app_placed = term.cursor_position_override.is_some();
    if is_focused
        && term.cursor_visible
        && cursor_lit
        && (app_placed
            || (term.scrollback_offset == term.snapshot_scrollback_offset && !has_selection))
    {
        let cursor_x = term.cursor_col;
        let cursor_y = extra_top.saturating_add(term.cursor_row);
        if cursor_x < local_bounds.w && cursor_y < local_bounds.h {
            let caret =
                CursorPlacement::tracked(state.ctx.cursor_position, state.ctx.tree, node_id);
            caret.place(
                state.f,
                crate::render::layout::Position::new(cursor_x, cursor_y),
            );
        }
    }
}

#[cfg(feature = "terminal")]
fn paint_terminal_overscan_row(
    buf: &mut crate::render::buffer::Buffer,
    paint: &TerminalRowPaint<'_>,
    overscan: &crate::widgets::internal::TerminalOverscanRow,
    selection_row: usize,
    row_area: crate::render::layout::Rect,
) {
    if let Some(cells) = &overscan.cell_layout {
        let mut write = terminal_cell_writer(buf, paint, selection_row, row_area, 0);
        for (col, width, span) in cells {
            write(*col, *width, &span.content, span.style);
        }
    } else {
        paint_terminal_spans(
            buf,
            paint,
            selection_row,
            row_area,
            0,
            &overscan.spans,
            paint.paint_selection.as_ref(),
        );
    }
    let limit = usize::from(row_area.width.min(paint.content_w));
    for underline in &overscan.underlines {
        let start = underline.start_col.min(limit);
        let end = underline.end_col.max(start).min(limit);
        if start < end {
            decorations::underline(
                buf,
                row_area.y,
                (row_area.x + start as u16)..(row_area.x + end as u16),
                underline.style,
                underline.color.map(to_cell_color),
            );
        }
    }
    for link in &overscan.hyperlinks {
        let start = link.start_col.min(limit);
        let end = link.end_col.max(start).min(limit);
        if start < end {
            decorations::link(
                buf,
                row_area.y,
                (row_area.x + start as u16)..(row_area.x + end as u16),
                paint.hyperlink(link.uri.clone()),
            );
        }
    }
}

pub(crate) fn terminal_cursor_position(
    node: &crate::widgets::internal::TerminalNode,
    rect: Rect,
    clip_rect: Option<Rect>,
    parent_integrated_v_edge: bool,
) -> Option<crate::render::layout::Position> {
    let inner = rect.inner(node.border, node.padding);
    if inner.w == 0 || inner.h == 0 {
        return None;
    }

    let layout = terminal_content_layout(
        inner,
        node.border,
        node.scrollbar,
        node.scrollbar_variant,
        node.scrollbar_gap,
        node.total_scrollback_rows,
        parent_integrated_v_edge,
    );
    let content_rect = layout.content_rect;
    let cursor_x = content_rect.x.saturating_add(node.cursor_col as i16);
    let cursor_y = content_rect.y.saturating_add(node.cursor_row as i16);
    if !is_cursor_visible(cursor_x, cursor_y, content_rect, clip_rect) {
        return None;
    }

    Some(crate::render::layout::Position::new(
        cursor_x as u16,
        cursor_y as u16,
    ))
}

#[cfg(test)]
mod row_paint_tests {
    use crate::render::buffer::Buffer;
    use crate::render::layout::Rect as RRect;
    use crate::render::primitives::{Paragraph, Widget};
    use crate::render::style::{Color as RColor, Modifier, Style as RStyle};
    use crate::render::text::{Line, Span as RSpan};

    use super::{clip_spans_no_ellipsis, paint_terminal_row};

    /// The path every row took before the ASCII fast path existed.
    fn paint_with_paragraph(
        buf: &mut Buffer,
        spans: Vec<RSpan<'_>>,
        row_area: RRect,
        content_w: u16,
        dx: u16,
    ) {
        let line = Line::from(clip_spans_no_ellipsis(spans, content_w));
        Paragraph::new(vec![line])
            .scroll((0, dx))
            .render(row_area, buf);
    }

    /// A buffer whose cells already carry symbols and styles, so a writer that skips a cell or
    /// replaces a style it should only have patched shows up as a difference.
    fn painted_buffer(area: RRect) -> Buffer {
        let mut buf = Buffer::empty(area);
        for y in area.top()..area.bottom() {
            for x in area.left()..area.right() {
                buf[(x, y)]
                    .set_symbol(if (x + y) % 2 == 0 { "#" } else { "." })
                    .set_style(
                        RStyle::new()
                            .fg(RColor::Indexed((x % 7) as u8))
                            .bg(RColor::Indexed((y % 5) as u8))
                            .add_modifier(Modifier::UNDERLINED),
                    );
            }
        }
        buf
    }

    fn rows() -> Vec<Vec<RSpan<'static>>> {
        let red = RStyle::new().fg(RColor::Red);
        let on_blue = RStyle::new().bg(RColor::Blue).add_modifier(Modifier::BOLD);
        let unbold = RStyle::new().remove_modifier(Modifier::UNDERLINED);
        vec![
            vec![],
            vec![RSpan::raw("")],
            vec![RSpan::styled("hello world", red)],
            vec![
                RSpan::styled("ab", red),
                RSpan::raw(" "),
                RSpan::styled("cdefghijklmnopqrstuvwxyz0123456789", on_blue),
            ],
            vec![RSpan::styled("x".repeat(80), unbold)],
            vec![RSpan::raw("wide 日本語 text")],
            vec![
                RSpan::styled("✓ a界", red),
                RSpan::styled("b", on_blue),
                RSpan::raw(" e\u{301} end"),
            ],
            vec![RSpan::styled("a👩‍💻b", red), RSpan::raw("tail")],
            vec![RSpan::raw("e\u{301}combining")],
            vec![RSpan::raw("tab\there"), RSpan::styled("bell\u{7}", red)],
            vec![RSpan::raw("del\u{7f}x")],
            vec![RSpan::raw("abc"), RSpan::raw("界界界界"), RSpan::raw("z")],
        ]
    }

    #[test]
    fn paint_terminal_row_matches_paragraph() {
        let buf_area = RRect::new(0, 0, 24, 1);
        for spans in rows() {
            for (x, width) in [(0, 24), (3, 10), (5, 19), (0, 1), (2, 0)] {
                for content_w in [0, 1, 4, 9, 24, u16::MAX] {
                    for dx in [0, 1, 3] {
                        let row_area = RRect::new(x, 0, width, 1).intersection(buf_area);
                        let mut expected = painted_buffer(buf_area);
                        let mut actual = expected.clone();
                        paint_with_paragraph(&mut expected, spans.clone(), row_area, content_w, dx);
                        paint_terminal_row(&mut actual, spans.clone(), row_area, content_w, dx);
                        assert_eq!(
                            actual, expected,
                            "spans {spans:?} at x {x} width {width} content_w {content_w} dx {dx}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn clipped_wide_glyph_leaves_room_for_the_next_styled_span() {
        let area = RRect::new(0, 0, 5, 1);
        let mut actual = painted_buffer(area);
        let mut expected = actual.clone();
        let red = RStyle::new().fg(RColor::Red);
        let blue = RStyle::new().bg(RColor::Blue);
        let spans = vec![
            RSpan::styled("e\u{301}👩‍💻界", red),
            RSpan::styled(String::from("βγ"), blue),
        ];
        // Four columns fit the accented e, the joined emoji and β. Scroll past the e.
        paint_terminal_row(&mut actual, spans, area, 4, 1);
        Paragraph::new(Line::from(vec![
            RSpan::styled("👩‍💻", red),
            RSpan::styled("β", blue),
        ]))
        .render(area, &mut expected);
        assert_eq!(actual, expected);
    }

    #[test]
    fn ascii_selection_matches_grapheme_selection() {
        use super::{select_ascii_columns, select_columns_by_grapheme};
        use crate::style::{Color, Span, Style};

        let rows = [
            vec![Span::new("hello world")],
            vec![
                Span::new("ab").style(Style::new().fg(Color::Red)),
                Span::new(""),
                Span::new(" cd ").style(Style::new().bg(Color::Blue).bold()),
                Span::new("efghij"),
            ],
        ];
        let selected = Style::new().bg(Color::Yellow).fg(Color::Black);
        let base = Style::new().fg(Color::Green);
        let area = RRect::new(0, 0, 16, 1);
        for spans in &rows {
            for col_start in 0..14 {
                for col_end in col_start + 1..15 {
                    let mut expected = painted_buffer(area);
                    let mut actual = expected.clone();
                    paint_terminal_row(
                        &mut expected,
                        select_columns_by_grapheme(spans, col_start, col_end, selected, base),
                        area,
                        16,
                        0,
                    );
                    paint_terminal_row(
                        &mut actual,
                        select_ascii_columns(spans, col_start, col_end, selected, base),
                        area,
                        16,
                        0,
                    );
                    assert_eq!(
                        actual, expected,
                        "{spans:?} selecting {col_start}..{col_end}"
                    );
                }
            }
        }
    }

    /// Not a correctness test: `cargo test --release --features terminal --lib
    /// paint_terminal_rows_timing -- --ignored --nocapture` prints how long a full 200x60 screen
    /// of shell output takes through each path.
    #[test]
    #[ignore = "timing probe, run by hand"]
    fn paint_terminal_rows_timing() {
        use std::hint::black_box;
        use std::time::Instant;

        let area = RRect::new(0, 0, 200, 60);
        let prompt = RStyle::new().fg(RColor::Green).add_modifier(Modifier::BOLD);
        let rows: Vec<Vec<RSpan<'static>>> = (0..60)
            .map(|row| {
                let text = format!("{row:>6} {}", "lorem ipsum dolor sit amet ".repeat(7));
                vec![
                    RSpan::styled("user@host", prompt),
                    RSpan::raw(" $ "),
                    RSpan::raw(text[..188].to_string()),
                ]
            })
            .collect();
        let frames = 2_000;
        let mut buf = Buffer::empty(area);
        for (name, fast) in [("paragraph", false), ("direct", true)] {
            let start = Instant::now();
            for _ in 0..frames {
                for (y, spans) in rows.iter().enumerate() {
                    let row_area = RRect::new(0, y as u16, 200, 1);
                    if fast {
                        paint_terminal_row(&mut buf, spans.clone(), row_area, 200, 0);
                    } else {
                        paint_with_paragraph(&mut buf, spans.clone(), row_area, 200, 0);
                    }
                }
                black_box(&buf);
            }
            println!("{name}: {:?} per 200x60 frame", start.elapsed() / frames);
        }
    }
}

#[cfg(test)]
mod selection_tests {
    use super::*;
    use crate::utils::{GridPos, GridSelection};
    use crate::widgets::terminal_selection_text;

    #[test]
    fn renderer_and_extractor_agree_for_wide_joined_emoji() {
        let lines = vec![vec![Span::new("a👩‍💻b")]];
        let selection = GridSelection {
            anchor: GridPos { row: 0, col: 1 },
            cursor: GridPos { row: 0, col: 3 },
        };
        let selected_style = Style::new().bg(crate::style::Color::Red);
        let rendered =
            apply_column_selection_to_spans(&lines[0], 1, 3, selected_style, Style::default());
        let selected_render_text: String = rendered
            .iter()
            .filter(|span| span.style == to_cell_style(selected_style))
            .map(|span| span.content.as_ref())
            .collect();

        assert_eq!(selected_render_text, "👩‍💻");
        assert_eq!(
            terminal_selection_text(&lines, &selection),
            selected_render_text
        );
    }
}
