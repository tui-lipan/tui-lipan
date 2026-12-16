//! Standalone benchmark runner for `libghostty-vt` 1.0.2 using its direct C API.
//!
//! Calls only documented upstream `<ghostty/vt.h>` C functions through `ghostty-vt-sys`
//! (none of tui-lipan's adapter layer or `tl_*` helpers).

use std::ptr;

use ghostty_vt_sys as sys;
use standalone_vt_common::canonical::{
    ATTR_BOLD, ATTR_DIM, ATTR_HIDDEN, ATTR_INVERSE, ATTR_ITALIC, ATTR_STRIKEOUT, ATTR_UNDERLINE,
    ATTR_WIDE, ATTR_WIDE_SPACER, CanonicalCell, CanonicalColor, CanonicalCursor, ViewportMirror,
    hash_combining_str_tail,
};
use standalone_vt_common::runner::{VtEngine, run_cli};

struct GhosttyEngine {
    raw: sys::GhosttyTerminal,
    render_state: sys::GhosttyRenderState,
    row_iter: sys::GhosttyRenderStateRowIterator,
    row_cells: sys::GhosttyRenderStateRowCells,
    rows: u16,
    cols: u16,
}

impl Drop for GhosttyEngine {
    fn drop(&mut self) {
        // SAFETY: all four handles were created by `*_new` and owned exclusively by `self`.
        unsafe {
            sys::ghostty_render_state_row_cells_free(self.row_cells);
            sys::ghostty_render_state_row_iterator_free(self.row_iter);
            sys::ghostty_render_state_free(self.render_state);
            sys::ghostty_terminal_free(self.raw);
        }
    }
}

#[inline]
fn map_style_color(c: sys::GhosttyStyleColor) -> CanonicalColor {
    // SAFETY: union arm is selected by `c.tag`.
    unsafe {
        match i32::from(c.tag) {
            sys::GHOSTTY_STYLE_COLOR_PALETTE => CanonicalColor::Indexed(c.value.palette),
            sys::GHOSTTY_STYLE_COLOR_RGB => {
                CanonicalColor::Rgb(c.value.rgb.r, c.value.rgb.g, c.value.rgb.b)
            }
            _ => CanonicalColor::Default,
        }
    }
}

#[inline]
fn read_render_cell(cells: sys::GhosttyRenderStateRowCells) -> CanonicalCell {
    // SAFETY: `cells` is positioned on a valid cell by `ghostty_render_state_row_cells_next`.
    unsafe {
        let mut raw_cell: sys::GhosttyCell = 0;
        sys::ghostty_render_state_row_cells_get(
            cells,
            sys::GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_RAW,
            (&raw mut raw_cell).cast(),
        );

        let mut tag: sys::GhosttyCellContentTag = 0;
        sys::ghostty_cell_get(
            raw_cell,
            sys::GHOSTTY_CELL_DATA_CONTENT_TAG,
            (&raw mut tag).cast(),
        );

        let mut wide: sys::GhosttyCellWide = 0;
        sys::ghostty_cell_get(
            raw_cell,
            sys::GHOSTTY_CELL_DATA_WIDE,
            (&raw mut wide).cast(),
        );
        let mut attrs = 0u16;
        if wide == sys::GHOSTTY_CELL_WIDE_WIDE {
            attrs |= ATTR_WIDE;
        } else if wide == sys::GHOSTTY_CELL_WIDE_SPACER_TAIL
            || wide == sys::GHOSTTY_CELL_WIDE_SPACER_HEAD
        {
            attrs |= ATTR_WIDE_SPACER;
        }

        if tag == sys::GHOSTTY_CELL_CONTENT_BG_COLOR_PALETTE {
            let mut idx: u8 = 0;
            sys::ghostty_cell_get(
                raw_cell,
                sys::GHOSTTY_CELL_DATA_COLOR_PALETTE,
                (&raw mut idx).cast(),
            );
            return CanonicalCell::new(
                ' ',
                0,
                attrs,
                CanonicalColor::Default,
                CanonicalColor::Indexed(idx),
            );
        }
        if tag == sys::GHOSTTY_CELL_CONTENT_BG_COLOR_RGB {
            let mut rgb = sys::GhosttyColorRgb { r: 0, g: 0, b: 0 };
            sys::ghostty_cell_get(
                raw_cell,
                sys::GHOSTTY_CELL_DATA_COLOR_RGB,
                (&raw mut rgb).cast(),
            );
            return CanonicalCell::new(
                ' ',
                0,
                attrs,
                CanonicalColor::Default,
                CanonicalColor::Rgb(rgb.r, rgb.g, rgb.b),
            );
        }

        let (ch, combining_hash) = if tag == sys::GHOSTTY_CELL_CONTENT_CODEPOINT_GRAPHEME {
            let mut stack = [0u8; 32];
            let mut buf = sys::GhosttyBuffer {
                ptr: stack.as_mut_ptr(),
                cap: stack.len(),
                len: 0,
            };
            let res = sys::ghostty_render_state_row_cells_get(
                cells,
                sys::GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_GRAPHEMES_UTF8,
                (&raw mut buf).cast(),
            );
            if res == sys::GHOSTTY_SUCCESS {
                let s = std::str::from_utf8(&stack[..buf.len.min(stack.len())]).unwrap_or(" ");
                hash_combining_str_tail(s)
            } else if res == sys::GHOSTTY_OUT_OF_SPACE {
                let mut heap = vec![0u8; buf.len];
                let mut hbuf = sys::GhosttyBuffer {
                    ptr: heap.as_mut_ptr(),
                    cap: heap.len(),
                    len: 0,
                };
                if sys::ghostty_render_state_row_cells_get(
                    cells,
                    sys::GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_GRAPHEMES_UTF8,
                    (&raw mut hbuf).cast(),
                ) == sys::GHOSTTY_SUCCESS
                {
                    let s = std::str::from_utf8(&heap[..hbuf.len.min(heap.len())]).unwrap_or(" ");
                    hash_combining_str_tail(s)
                } else {
                    (' ', 0)
                }
            } else {
                (' ', 0)
            }
        } else {
            let mut cp: u32 = 0;
            sys::ghostty_cell_get(
                raw_cell,
                sys::GHOSTTY_CELL_DATA_CODEPOINT,
                (&raw mut cp).cast(),
            );
            let ch = if cp == 0 {
                ' '
            } else {
                char::from_u32(cp).unwrap_or(' ')
            };
            (ch, 0)
        };

        let mut has_styling = false;
        sys::ghostty_render_state_row_cells_get(
            cells,
            sys::GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_HAS_STYLING,
            (&raw mut has_styling).cast(),
        );
        let (fg, bg) = if has_styling {
            let mut style: sys::GhosttyStyle = std::mem::zeroed();
            if sys::ghostty_render_state_row_cells_get(
                cells,
                sys::GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_STYLE,
                (&raw mut style).cast(),
            ) == sys::GHOSTTY_SUCCESS
            {
                if style.flags & sys::GHOSTTY_STYLE_FLAG_BOLD != 0 {
                    attrs |= ATTR_BOLD;
                }
                if style.flags & sys::GHOSTTY_STYLE_FLAG_ITALIC != 0 {
                    attrs |= ATTR_ITALIC;
                }
                if sys::ghostty_style_underline(&style) != sys::GHOSTTY_SGR_UNDERLINE_NONE {
                    attrs |= ATTR_UNDERLINE;
                }
                if style.flags & sys::GHOSTTY_STYLE_FLAG_FAINT != 0 {
                    attrs |= ATTR_DIM;
                }
                if style.flags & sys::GHOSTTY_STYLE_FLAG_INVERSE != 0 {
                    attrs |= ATTR_INVERSE;
                }
                if style.flags & sys::GHOSTTY_STYLE_FLAG_STRIKETHROUGH != 0 {
                    attrs |= ATTR_STRIKEOUT;
                }
                if style.flags & sys::GHOSTTY_STYLE_FLAG_INVISIBLE != 0 {
                    attrs |= ATTR_HIDDEN;
                }
                (
                    map_style_color(style.fg_color),
                    map_style_color(style.bg_color),
                )
            } else {
                (CanonicalColor::Default, CanonicalColor::Default)
            }
        } else {
            (CanonicalColor::Default, CanonicalColor::Default)
        };

        CanonicalCell::new(ch, combining_hash, attrs, fg, bg)
    }
}

impl GhosttyEngine {
    fn read_row_into(&mut self, mirror_row: &mut [CanonicalCell]) {
        // SAFETY: `row_iter` is positioned on a valid row and `row_cells` is pre-allocated.
        unsafe {
            let mut cells = self.row_cells;
            let res = sys::ghostty_render_state_row_get(
                self.row_iter,
                sys::GHOSTTY_RENDER_STATE_ROW_DATA_CELLS,
                (&raw mut cells).cast(),
            );
            if res != sys::GHOSTTY_SUCCESS {
                return;
            }
            let mut x = 0usize;
            while x < mirror_row.len() && sys::ghostty_render_state_row_cells_next(self.row_cells) {
                mirror_row[x] = read_render_cell(self.row_cells);
                x += 1;
            }
        }
    }

    fn read_all_rows_from_state(&mut self, mirror: &mut ViewportMirror) -> usize {
        // SAFETY: `render_state` was just updated; `row_iter` is pre-allocated.
        unsafe {
            let mut iter = self.row_iter;
            let res = sys::ghostty_render_state_get(
                self.render_state,
                sys::GHOSTTY_RENDER_STATE_DATA_ROW_ITERATOR,
                (&raw mut iter).cast(),
            );
            if res != sys::GHOSTTY_SUCCESS {
                return 0;
            }
            let mut y = 0usize;
            while y < mirror.rows && sys::ghostty_render_state_row_iterator_next(self.row_iter) {
                let row = mirror.row_mut(y);
                self.read_row_into(row);
                y += 1;
            }
            y
        }
    }
}

impl VtEngine for GhosttyEngine {
    const NAME: &'static str = "libghostty-vt";
    const VERSION: &'static str = sys::LIBGHOSTTY_VT_VERSION;
    const SUPPORTS_MODE_2027: bool = true;
    const SUPPORTS_IDLE_COMPRESS: bool = true;
    const PAGE_GRANULAR_HISTORY: bool = true;

    fn new(rows: u16, cols: u16, history: usize) -> Self {
        let mut raw: sys::GhosttyTerminal = ptr::null_mut();
        let mut render_state: sys::GhosttyRenderState = ptr::null_mut();
        let mut row_iter: sys::GhosttyRenderStateRowIterator = ptr::null_mut();
        let mut row_cells: sys::GhosttyRenderStateRowCells = ptr::null_mut();
        // SAFETY: out-pointers are valid; all handles are checked for success and freed in Drop.
        unsafe {
            assert_eq!(
                sys::ghostty_terminal_new(ptr::null(), &raw mut raw, cols, rows),
                sys::GHOSTTY_SUCCESS
            );
            // Match line-based history limit; remove Ghostty's 10 KiB default byte cap.
            let max_bytes = usize::MAX;
            let max_lines = history;
            assert_eq!(
                sys::ghostty_terminal_set(
                    raw,
                    sys::GHOSTTY_TERMINAL_OPT_SCROLLBACK_MAX_BYTES,
                    (&raw const max_bytes).cast(),
                ),
                sys::GHOSTTY_SUCCESS
            );
            assert_eq!(
                sys::ghostty_terminal_set(
                    raw,
                    sys::GHOSTTY_TERMINAL_OPT_SCROLLBACK_MAX_LINES,
                    (&raw const max_lines).cast(),
                ),
                sys::GHOSTTY_SUCCESS
            );
            // Align DEC mode 2027 default to OFF across all engines.
            let mode_cfg = sys::GhosttyTerminalModeConfig {
                mode: sys::GHOSTTY_MODE_GRAPHEME_CLUSTER,
                value: false,
            };
            assert_eq!(
                sys::ghostty_terminal_set(
                    raw,
                    sys::GHOSTTY_TERMINAL_OPT_MODE_DEFAULT,
                    (&raw const mode_cfg).cast(),
                ),
                sys::GHOSTTY_SUCCESS
            );
            assert_eq!(
                sys::ghostty_render_state_new(ptr::null(), &raw mut render_state),
                sys::GHOSTTY_SUCCESS
            );
            assert_eq!(
                sys::ghostty_render_state_row_iterator_new(ptr::null(), &raw mut row_iter),
                sys::GHOSTTY_SUCCESS
            );
            assert_eq!(
                sys::ghostty_render_state_row_cells_new(ptr::null(), &raw mut row_cells),
                sys::GHOSTTY_SUCCESS
            );
        }
        Self {
            raw,
            render_state,
            row_iter,
            row_cells,
            rows,
            cols,
        }
    }

    #[inline]
    fn feed(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        // SAFETY: `self.raw` is live and `bytes` is readable for `bytes.len()`.
        unsafe {
            sys::ghostty_terminal_vt_write(self.raw, bytes.as_ptr(), bytes.len());
        }
    }

    fn resize(&mut self, rows: u16, cols: u16) {
        // SAFETY: `self.raw` is live.
        unsafe {
            assert_eq!(
                sys::ghostty_terminal_resize(self.raw, cols, rows, 0, 0),
                sys::GHOSTTY_SUCCESS
            );
        }
        self.rows = rows;
        self.cols = cols;
    }

    fn history_size(&self) -> usize {
        let mut out = 0usize;
        // SAFETY: `DATA_SCROLLBACK_ROWS` writes `usize`.
        unsafe {
            sys::ghostty_terminal_get(
                self.raw,
                sys::GHOSTTY_TERMINAL_DATA_SCROLLBACK_ROWS,
                (&raw mut out).cast(),
            );
        }
        out
    }

    fn cursor(&self) -> CanonicalCursor {
        let mut x = 0u16;
        let mut y = 0u16;
        let mut visible = true;
        // SAFETY: `CURSOR_X`/`CURSOR_Y` write `u16`, `CURSOR_VISIBLE` writes `bool`.
        unsafe {
            sys::ghostty_terminal_get(
                self.raw,
                sys::GHOSTTY_TERMINAL_DATA_CURSOR_X,
                (&raw mut x).cast(),
            );
            sys::ghostty_terminal_get(
                self.raw,
                sys::GHOSTTY_TERMINAL_DATA_CURSOR_Y,
                (&raw mut y).cast(),
            );
            sys::ghostty_terminal_get(
                self.raw,
                sys::GHOSTTY_TERMINAL_DATA_CURSOR_VISIBLE,
                (&raw mut visible).cast(),
            );
        }
        CanonicalCursor {
            row: usize::from(y),
            col: usize::from(x),
            visible,
        }
    }

    fn extract_text(&self) -> String {
        let mut formatter: sys::GhosttyFormatter = ptr::null_mut();
        let mut ptr_out: *mut u8 = ptr::null_mut();
        let mut len_out = 0usize;
        // SAFETY: formatter borrows `self.raw` only until `ghostty_formatter_free`; allocated
        // buffer is freed via `ghostty_free`.
        unsafe {
            assert_eq!(
                sys::ghostty_formatter_terminal_new(ptr::null(), &raw mut formatter, self.raw),
                sys::GHOSTTY_SUCCESS
            );
            let format = sys::GHOSTTY_FORMATTER_FORMAT_PLAIN;
            assert_eq!(
                sys::ghostty_formatter_set(
                    formatter,
                    sys::GHOSTTY_FORMATTER_OPT_EMIT,
                    (&raw const format).cast(),
                ),
                sys::GHOSTTY_SUCCESS
            );
            let res = sys::ghostty_formatter_format_alloc(
                formatter,
                ptr::null(),
                &raw mut ptr_out,
                &raw mut len_out,
            );
            sys::ghostty_formatter_free(formatter);
            if res != sys::GHOSTTY_SUCCESS || ptr_out.is_null() || len_out == 0 {
                return String::new();
            }
            let slice = std::slice::from_raw_parts(ptr_out, len_out);
            let text = String::from_utf8_lossy(slice).into_owned();
            sys::ghostty_free(ptr::null(), ptr_out, len_out);
            text
        }
    }

    fn read_full_viewport(&mut self, mirror: &mut ViewportMirror) {
        // SAFETY: live handles.
        unsafe {
            assert_eq!(
                sys::ghostty_render_state_update(self.render_state, self.raw),
                sys::GHOSTTY_SUCCESS
            );
        }
        let _ = self.read_all_rows_from_state(mirror);
        mirror.cursor = self.cursor();
        // SAFETY: live render state.
        unsafe {
            sys::ghostty_render_state_clean(self.render_state);
        }
    }

    fn sync_damaged_viewport(&mut self, mirror: &mut ViewportMirror) -> usize {
        // SAFETY: live handles.
        unsafe {
            assert_eq!(
                sys::ghostty_render_state_update(self.render_state, self.raw),
                sys::GHOSTTY_SUCCESS
            );
            let mut dirty: sys::GhosttyRenderStateDirty = sys::GHOSTTY_RENDER_STATE_DIRTY_FULL;
            sys::ghostty_render_state_get(
                self.render_state,
                sys::GHOSTTY_RENDER_STATE_DATA_DIRTY,
                (&raw mut dirty).cast(),
            );
            let touched = match dirty {
                sys::GHOSTTY_RENDER_STATE_DIRTY_FALSE => 0,
                sys::GHOSTTY_RENDER_STATE_DIRTY_PARTIAL => {
                    let mut iter = self.row_iter;
                    let res = sys::ghostty_render_state_get(
                        self.render_state,
                        sys::GHOSTTY_RENDER_STATE_DATA_ROW_ITERATOR,
                        (&raw mut iter).cast(),
                    );
                    if res != sys::GHOSTTY_SUCCESS {
                        0
                    } else {
                        let mut count = 0usize;
                        let mut y: u16 = 0;
                        while sys::ghostty_render_state_row_iterator_next_dirty(
                            self.row_iter,
                            &raw mut y,
                        ) {
                            let row_idx = usize::from(y);
                            if row_idx < mirror.rows {
                                let dst = mirror.row_mut(row_idx);
                                self.read_row_into(dst);
                                count += 1;
                            }
                        }
                        count
                    }
                }
                _ => self.read_all_rows_from_state(mirror),
            };
            mirror.cursor = self.cursor();
            sys::ghostty_render_state_clean(self.render_state);
            touched
        }
    }

    fn reset_damage(&mut self) {
        // SAFETY: consume any pending dirty state and mark clean.
        unsafe {
            let _ = sys::ghostty_render_state_update(self.render_state, self.raw);
            sys::ghostty_render_state_clean(self.render_state);
        }
    }

    fn compress_idle(&mut self) -> bool {
        let mut out: sys::GhosttyTerminalCompressionResult = 0;
        // SAFETY: live terminal.
        let res = unsafe {
            sys::ghostty_terminal_compress(
                self.raw,
                sys::GHOSTTY_TERMINAL_COMPRESSION_MODE_FULL,
                &raw mut out,
            )
        };
        res == sys::GHOSTTY_SUCCESS && out != sys::GHOSTTY_TERMINAL_COMPRESSION_RESULT_UNSUPPORTED
    }
}

fn main() {
    run_cli::<GhosttyEngine>();
}

#[cfg(test)]
mod tests {
    use super::*;
    use standalone_vt_common::expected::{
        check_app_expected, check_lines_match, expected_styled_viewport,
    };
    use standalone_vt_common::workloads::{
        APP_RECORDINGS, DEFAULT_COLS, DEFAULT_ROWS, build_resize_workload, default_corpus_dir,
        find_resize_spec, load_corpus_file, styled_viewport_line,
    };

    #[test]
    fn styled_viewport_matches_independent_expected() {
        let mut eng = GhosttyEngine::new(DEFAULT_ROWS, DEFAULT_COLS, 200);
        for y in 0..usize::from(DEFAULT_ROWS) {
            eng.feed(styled_viewport_line(y).as_bytes());
        }
        eng.feed(b"\x1b[1;1H");
        let mut mirror = ViewportMirror::new(usize::from(DEFAULT_ROWS), usize::from(DEFAULT_COLS));
        eng.read_full_viewport(&mut mirror);
        let expected = expected_styled_viewport(0, 0);
        assert_eq!(mirror.first_diff(&expected), None);
    }

    #[test]
    fn incremental_damage_matches_fresh_viewport() {
        let mut eng = GhosttyEngine::new(DEFAULT_ROWS, DEFAULT_COLS, 200);
        for y in 0..usize::from(DEFAULT_ROWS) {
            eng.feed(styled_viewport_line(y).as_bytes());
        }
        let mut mirror = ViewportMirror::new(usize::from(DEFAULT_ROWS), usize::from(DEFAULT_COLS));
        eng.read_full_viewport(&mut mirror);
        eng.reset_damage();
        for i in 0..50 {
            let row = 1 + (i * 7) % 39;
            eng.feed(format!("\x1b[40;1H\x1b[Kline {row:02}\x1b[{row};2H").as_bytes());
            let _ = eng.sync_damaged_viewport(&mut mirror);
        }
        let mut fresh = ViewportMirror::new(usize::from(DEFAULT_ROWS), usize::from(DEFAULT_COLS));
        eng.read_full_viewport(&mut fresh);
        assert_eq!(mirror.first_diff(&fresh), None);
    }

    #[test]
    fn corpus_recordings_and_resize_roundtrip_match_expected() {
        let corpus = default_corpus_dir();
        for rec in APP_RECORDINGS {
            let bytes = load_corpus_file(&corpus, rec.filename);
            let mut eng = GhosttyEngine::new(rec.rows, rec.cols, rec.history);
            eng.feed(&bytes);
            assert!(
                check_app_expected(rec.id, &eng.extract_text()).is_ok(),
                "corpus check failed for {}",
                rec.id
            );
        }
        for id in [
            "resize-ascii-10k",
            "resize-styled-10k",
            "resize-cjk-10k",
            "resize-emoji-10k",
        ] {
            let mut spec = find_resize_spec(id);
            spec.line_count = 120;
            let (bytes, expected) = build_resize_workload(spec);
            let mut eng = GhosttyEngine::new(spec.rows, spec.start_cols, spec.history_limit);
            eng.feed(&bytes);
            eng.resize(spec.rows, spec.narrow_cols);
            eng.resize(spec.rows, spec.start_cols);
            assert!(
                check_lines_match(&eng.extract_text(), &expected, true).is_ok(),
                "resize roundtrip failed for {id}"
            );
        }
    }
}
