//! Incremental streaming Markdown formatting for [`MarkdownFormatter`].
//!
//! Reuses completed top-level blocks across blank lines and maintains safe
//! checkpoints inside a single growing unfinished paragraph, tight list, or
//! fenced code block. Always reuses the existing block/inline/list parsers for
//! the uncommitted suffix and falls back conservatively to the last safe block
//! boundary (or a full parse) on any ambiguous syntax transition.

#[cfg(test)]
use std::cell::Cell;
use std::sync::Arc;

use crate::style::{Span, Style};

use super::format::{
    DocumentStyles, FormatInput, FormattedBlock, FormattedDocument, FormattedLine, FormattedLink,
    FormattedList,
};
use super::format_markdown::{
    FenceOpen, MarkdownFormatter, MarkdownSpacing, ParsedBlock, ParsedBlockKind, SourceSpacing,
    blank_line_block, build_fenced_block_from_code, fenced_block_kind, is_fence_close,
    last_visual_source_line, line_leading_columns, lines_end_with_colon, looks_like_table_row,
    looks_like_table_separator, parse_blocks, parse_fence_start, parse_indented_list_line,
    parse_inline, parse_list_marker, push_stripped_leading_columns, strip_inline_prefix,
};

#[cfg(test)]
thread_local! {
    static STREAM_PARSED_BYTES: Cell<usize> = const { Cell::new(0) };
}

#[cfg(test)]
pub(super) fn reset_stream_parse_metrics() {
    STREAM_PARSED_BYTES.with(|c| c.set(0));
}

#[cfg(test)]
pub(super) fn stream_parse_metrics() -> usize {
    STREAM_PARSED_BYTES.with(Cell::get)
}

#[inline]
fn record_parsed_bytes(bytes: usize) {
    #[cfg(test)]
    STREAM_PARSED_BYTES.with(|c| c.set(c.get().saturating_add(bytes)));
    #[cfg(not(test))]
    let _ = bytes;
}

/// Safe top-level block boundary (after a blank line whose following line is
/// terminated, or right after a permanently terminated closed block).
#[derive(Clone, Copy)]
struct BlockCheckpoint {
    byte: usize,
    line: usize,
    blocks: usize,
    previous: ParsedBlockKind,
    prev_end_line: Option<usize>,
    blank: Option<usize>,
}

/// Streaming checkpoint attached to a live `SharedDocument`.
#[derive(Clone)]
pub(super) struct StreamCheckpoint {
    block_boundary: Option<BlockCheckpoint>,
    tail: Option<TailCheckpoint>,
}

#[derive(Clone)]
enum TailCheckpoint {
    Paragraph(ParagraphCheckpoint),
    Fence(FenceCheckpoint),
    List(ListCheckpoint),
}

/// Safe prefix checkpoint inside a single growing line parsed by `parse_inline`.
#[derive(Clone)]
struct InlineCheckpoint {
    cut_byte: usize,
    prefix_spans: Vec<Span>,
    prefix_links: Vec<FormattedLink>,
    prefix_rendered_bytes: usize,
    splits_text_event: bool,
}

#[derive(Clone)]
struct ActiveInlineLine {
    /// Byte offset in `value` where the inline text slice begins.
    text_start_byte: usize,
    /// Byte offset in `value` where the raw source line begins.
    line_start_byte: usize,
    source_line: usize,
    inline: InlineCheckpoint,
}

#[derive(Clone)]
struct ParagraphCheckpoint {
    block_idx: usize,
    committed_lines: usize,
    resume_byte: usize,
    resume_line: usize,
    active_line: Option<ActiveInlineLine>,
}

#[derive(Clone)]
struct FenceCheckpoint {
    block_idx: usize,
    marker: char,
    len: usize,
    lang: Option<Arc<str>>,
    indent: usize,
    source_line_start: usize,
    committed_line_count: usize,
    committed_code_bytes: usize,
    resume_byte: usize,
    resume_line: usize,
}

#[derive(Clone)]
struct ListCheckpoint {
    block_idx: usize,
    ordered: bool,
    start: usize,
    source_line_start: usize,
    /// Completed top-level sibling items (`old_list.items[..completed_items]`).
    completed_items: usize,
    /// Start of the last item's marker line (`old_list.items[completed_items]`).
    last_item_byte: usize,
    last_item_line: usize,
    /// Optional single-line inline checkpoint when the last item is a single
    /// growing unterminated line (e.g. `- <long prose>`).
    active_single_line: Option<ActiveInlineLine>,
}

#[derive(Clone, Copy)]
struct SourceLine<'a> {
    line_no: usize,
    byte_start: usize,
    text: &'a str,
}

fn split_lines(value: &str, start_byte: usize, start_line: usize) -> Vec<SourceLine<'_>> {
    let mut lines = Vec::new();
    let mut offset = start_byte;
    for (idx, text) in value[start_byte..].split('\n').enumerate() {
        lines.push(SourceLine {
            line_no: start_line + idx,
            byte_start: offset,
            text,
        });
        offset += text.len() + 1;
    }
    lines
}

fn can_become_table_separator(line: &str) -> bool {
    line.chars()
        .all(|ch| matches!(ch, '-' | ':' | '|') || ch.is_whitespace())
}

// ─── Entry point ────────────────────────────────────────────────────────────

pub(super) fn format_markdown_stream(
    fmt: &MarkdownFormatter,
    input: FormatInput<'_>,
    prefix: Option<(&FormattedDocument, &StreamCheckpoint)>,
    capture_checkpoint: bool,
) -> (FormattedDocument, Option<StreamCheckpoint>) {
    let styles = if fmt.styles == DocumentStyles::default() {
        input.document_styles.unwrap_or(&fmt.styles)
    } else {
        &fmt.styles
    };

    if let Some((prev_doc, cp)) = prefix {
        if let Some(tail) = &cp.tail {
            let resumed = match tail {
                TailCheckpoint::Paragraph(p) => resume_paragraph(
                    input.value,
                    prev_doc,
                    cp.block_boundary,
                    p,
                    fmt,
                    styles,
                    capture_checkpoint,
                ),
                TailCheckpoint::Fence(f) => resume_fence(
                    input.value,
                    prev_doc,
                    cp.block_boundary,
                    f,
                    fmt,
                    styles,
                    capture_checkpoint,
                ),
                TailCheckpoint::List(l) => resume_list(
                    input.value,
                    prev_doc,
                    cp.block_boundary,
                    l,
                    fmt,
                    styles,
                    capture_checkpoint,
                ),
            };
            if let Some(result) = resumed {
                return result;
            }
        }
        if let Some(boundary) = cp.block_boundary {
            return format_from_boundary(
                input.value,
                Some((prev_doc, boundary)),
                fmt,
                styles,
                capture_checkpoint,
            );
        }
    }

    format_from_boundary(input.value, None, fmt, styles, capture_checkpoint)
}

fn format_from_boundary(
    value: &str,
    prefix: Option<(&FormattedDocument, BlockCheckpoint)>,
    fmt: &MarkdownFormatter,
    styles: &DocumentStyles,
    capture_checkpoint: bool,
) -> (FormattedDocument, Option<StreamCheckpoint>) {
    let (start_byte, start_line) = prefix.map_or((0, 0), |(_, p)| (p.byte, p.line));
    if capture_checkpoint {
        record_parsed_bytes(value.len().saturating_sub(start_byte));
    }

    let src_lines = split_lines(value, start_byte, start_line);
    let pairs: Vec<(usize, &str)> = src_lines.iter().map(|l| (l.line_no, l.text)).collect();
    let parsed = parse_blocks(&pairs, fmt, styles);

    let (prefix_blocks, seed) = match prefix {
        Some((doc, p)) => (&doc.blocks[..p.blocks], Some(p)),
        None => (&[][..], None),
    };
    let (mut blocks, block_boundary, last_kind) = space_tail_blocks(
        prefix_blocks,
        seed,
        parsed,
        fmt.spacing,
        &src_lines,
        start_line,
    );

    let next = capture_checkpoint
        .then(|| {
            let tail =
                build_tail_checkpoint(&mut blocks, last_kind, &src_lines, start_line, fmt, styles);
            (block_boundary.is_some() || tail.is_some()).then_some(StreamCheckpoint {
                block_boundary,
                tail,
            })
        })
        .flatten();

    (FormattedDocument { blocks }, next)
}

/// Single shared top-level block spacer used by cold, boundary, paragraph,
/// fence, and list resume paths.
fn space_tail_blocks(
    prefix_blocks: &[FormattedBlock],
    initial: Option<BlockCheckpoint>,
    parsed: Vec<ParsedBlock>,
    spacing: MarkdownSpacing,
    src_lines: &[SourceLine<'_>],
    start_line: usize,
) -> (
    Vec<FormattedBlock>,
    Option<BlockCheckpoint>,
    Option<ParsedBlockKind>,
) {
    let last_line = src_lines.last().map_or(start_line, |l| l.line_no);
    let has_content = parsed
        .iter()
        .any(|item| item.kind != ParsedBlockKind::Blank);
    if !has_content {
        if !prefix_blocks.is_empty() {
            return (prefix_blocks.to_vec(), initial, initial.map(|p| p.previous));
        }
        if spacing.between_blocks == SourceSpacing::Never {
            return (Vec::new(), None, None);
        }
        return (
            parsed.into_iter().take(1).map(|item| item.block).collect(),
            None,
            None,
        );
    }

    let mut checkpoint = initial;
    let mut out = Vec::with_capacity(prefix_blocks.len() + parsed.len());
    out.extend_from_slice(prefix_blocks);
    let mut prev_kind = initial.map(|p| p.previous);
    let mut prev_end_line = initial.and_then(|p| p.prev_end_line);
    let mut pending_blank = initial.and_then(|p| p.blank);

    for item in parsed {
        if item.kind == ParsedBlockKind::Blank {
            if prev_kind.is_some() && pending_blank.is_none() {
                pending_blank = Some(item.source_line);
            }
            continue;
        }

        if item.source_line < last_line
            && item.source_line >= start_line
            && let (Some(previous), Some(blank)) = (prev_kind, pending_blank)
        {
            checkpoint = Some(BlockCheckpoint {
                byte: src_lines[item.source_line - start_line].byte_start,
                line: item.source_line,
                blocks: out.len(),
                previous,
                prev_end_line,
                blank: Some(blank),
            });
        }

        if let Some(prev) = prev_kind
            && spacing.needs_blank_between(prev, item.kind, pending_blank.is_some())
        {
            let spacer_line =
                pending_blank.unwrap_or_else(|| prev_end_line.unwrap_or(item.source_line));
            out.push(blank_line_block(spacer_line));
        }
        pending_blank = None;
        prev_kind = Some(item.kind);
        prev_end_line = last_visual_source_line(&item.block).or(Some(item.source_line));
        out.push(item.block);
    }

    // A permanently terminated closed fence, heading, or HR can never merge with
    // following lines even without a blank line.
    if let Some(kind) = prev_kind
        && let Some(last_block) = out.last()
        && let Some(after_line) =
            closed_block_next_line(kind, last_block, src_lines, start_line, last_line)
        && after_line >= start_line
        && after_line <= last_line
        && checkpoint.is_none_or(|cp| cp.line < after_line)
    {
        checkpoint = Some(BlockCheckpoint {
            byte: src_lines[after_line - start_line].byte_start,
            line: after_line,
            blocks: out.len(),
            previous: kind,
            prev_end_line,
            blank: None,
        });
    }

    (out, checkpoint, prev_kind)
}

fn closed_block_next_line(
    kind: ParsedBlockKind,
    block: &FormattedBlock,
    src_lines: &[SourceLine<'_>],
    start_line: usize,
    last_line: usize,
) -> Option<usize> {
    match (kind, block) {
        (ParsedBlockKind::Heading, FormattedBlock::Lines(lines)) => {
            let ln = lines.first()?.source_line;
            (ln < last_line).then_some(ln + 1)
        }
        (ParsedBlockKind::HorizontalRule, FormattedBlock::HorizontalRule { source_line }) => {
            (*source_line < last_line).then_some(*source_line + 1)
        }
        (ParsedBlockKind::CodeBlock | ParsedBlockKind::Diagram, _) => {
            let (source_line_start, code) = match block {
                FormattedBlock::CodeBlock(cb) => (cb.source_line_start, cb.code.as_ref()),
                FormattedBlock::Diagram(d) => (d.source_line_start, d.source_code.as_ref()),
                _ => return None,
            };
            if source_line_start < start_line {
                return None;
            }
            let open = parse_fence_start(src_lines.get(source_line_start - start_line)?.text)?;
            let body_lines = if code.is_empty()
                && src_lines
                    .get(source_line_start + 1 - start_line)
                    .is_some_and(|l| is_fence_close(l.text, open))
            {
                0
            } else {
                code.split('\n').count()
            };
            let close_line = source_line_start + 1 + body_lines;
            (close_line < last_line
                && src_lines
                    .get(close_line - start_line)
                    .is_some_and(|l| is_fence_close(l.text, open)))
            .then_some(close_line + 1)
        }
        _ => None,
    }
}

// ─── Tail checkpoint builders ───────────────────────────────────────────────

fn is_blank_line_block(block: &FormattedBlock) -> bool {
    matches!(
        block,
        FormattedBlock::Lines(lines)
            if lines.len() == 1
                && lines[0].spans.len() == 1
                && lines[0].spans[0].content.is_empty()
                && lines[0].links.is_empty()
    )
}

/// Returns true when `blocks[block_idx]` starts on the unterminated `last_line`
/// immediately after a `FormattedBlock::Table` with no intervening source blank
/// line. Appending `| ...` to `last_line` can turn it into another row of that
/// table even if it currently parses as a paragraph or list item.
fn unterminated_line_follows_table(
    blocks: &[FormattedBlock],
    block_idx: usize,
    last_line: usize,
) -> bool {
    let Some(FormattedBlock::Table(table)) = blocks[..block_idx]
        .iter()
        .rev()
        .find(|block| !is_blank_line_block(block))
    else {
        return false;
    };
    let table_next_line = table.source_line_start + 2 + table.rows.len();
    if table_next_line != last_line {
        return false;
    }
    match &blocks[block_idx] {
        FormattedBlock::Lines(lines) => lines
            .first()
            .is_some_and(|line| line.source_line == last_line),
        FormattedBlock::List(list) => list.source_line_start == last_line,
        _ => false,
    }
}

fn build_tail_checkpoint(
    blocks: &mut [FormattedBlock],
    last_kind: Option<ParsedBlockKind>,
    src_lines: &[SourceLine<'_>],
    start_line: usize,
    fmt: &MarkdownFormatter,
    styles: &DocumentStyles,
) -> Option<TailCheckpoint> {
    let kind = last_kind?;
    let block_idx = blocks.len().checked_sub(1)?;
    let last_line = src_lines.last()?.line_no;

    if unterminated_line_follows_table(blocks, block_idx, last_line) {
        return None;
    }

    match (kind, &mut blocks[block_idx]) {
        (ParsedBlockKind::Paragraph { .. }, FormattedBlock::Lines(lines)) => {
            build_paragraph_checkpoint(
                block_idx, lines, src_lines, start_line, last_line, fmt, styles,
            )
            .map(TailCheckpoint::Paragraph)
        }
        (
            ParsedBlockKind::CodeBlock | ParsedBlockKind::Diagram,
            FormattedBlock::CodeBlock(_) | FormattedBlock::Diagram(_),
        ) => build_fence_checkpoint(
            block_idx,
            &blocks[block_idx],
            src_lines,
            start_line,
            last_line,
        )
        .map(TailCheckpoint::Fence),
        (ParsedBlockKind::List, FormattedBlock::List(list)) => build_list_checkpoint(
            block_idx, list, src_lines, start_line, last_line, fmt, styles,
        )
        .map(TailCheckpoint::List),
        _ => None,
    }
}

fn build_paragraph_checkpoint(
    block_idx: usize,
    para_lines: &mut [FormattedLine],
    src_lines: &[SourceLine<'_>],
    start_line: usize,
    last_line: usize,
    fmt: &MarkdownFormatter,
    styles: &DocumentStyles,
) -> Option<ParagraphCheckpoint> {
    let mut committed_lines = 0usize;
    for line in para_lines.iter() {
        let ln = line.source_line;
        if ln >= last_line {
            break;
        }
        if ln >= start_line && ln + 1 == last_line {
            let raw = src_lines.get(ln - start_line)?.text;
            let next_raw = src_lines.get(last_line - start_line)?.text;
            if looks_like_table_row(raw) && can_become_table_separator(next_raw) {
                break;
            }
        }
        committed_lines += 1;
    }

    if committed_lines == para_lines.len() {
        let resume_line = para_lines.last()?.source_line + 1;
        if resume_line < start_line {
            return None;
        }
        let resume_byte = src_lines.get(resume_line - start_line)?.byte_start;
        return Some(ParagraphCheckpoint {
            block_idx,
            committed_lines,
            resume_byte,
            resume_line,
            active_line: None,
        });
    }

    let resume_line = para_lines[committed_lines].source_line;
    if resume_line < start_line {
        return None;
    }
    let resume_byte = src_lines.get(resume_line - start_line)?.byte_start;
    let active_line = if para_lines.last()?.source_line == last_line
        && committed_lines + 1 == para_lines.len()
        && last_line >= start_line
    {
        let last_src = src_lines.get(last_line - start_line)?;
        let last_mut = para_lines.last_mut()?;
        build_inline_checkpoint(last_src.text, last_mut, fmt, styles).map(|inline| {
            ActiveInlineLine {
                text_start_byte: last_src.byte_start,
                line_start_byte: last_src.byte_start,
                source_line: last_line,
                inline,
            }
        })
    } else {
        None
    };

    (committed_lines > 0 || active_line.is_some()).then_some(ParagraphCheckpoint {
        block_idx,
        committed_lines,
        resume_byte,
        resume_line,
        active_line,
    })
}

fn build_fence_checkpoint(
    block_idx: usize,
    block: &FormattedBlock,
    src_lines: &[SourceLine<'_>],
    start_line: usize,
    last_line: usize,
) -> Option<FenceCheckpoint> {
    let (source_line_start, lang) = match block {
        FormattedBlock::CodeBlock(cb) => (cb.source_line_start, cb.language.clone()),
        FormattedBlock::Diagram(d) => (d.source_line_start, Some(Arc::from("mermaid"))),
        _ => return None,
    };
    if source_line_start < start_line || source_line_start >= last_line {
        return None;
    }
    let open = parse_fence_start(src_lines.get(source_line_start - start_line)?.text)?;
    let lang = lang.or_else(|| open.lang.map(Arc::from));

    let body_start = source_line_start + 1;
    let mut i = body_start - start_line;
    let mut committed_line_count = 0usize;
    let mut committed_code_bytes = 0usize;
    let mut resume_line = body_start;
    let mut resume_byte = src_lines.get(i)?.byte_start;

    while i < src_lines.len() {
        let sl = src_lines[i];
        if is_fence_close(sl.text, open) {
            // If closed on the unterminated last line, keep a checkpoint right before it
            // so appending an info string (e.g. `rust`) safely reopens the fence.
            return (sl.line_no == last_line).then_some(FenceCheckpoint {
                block_idx,
                marker: open.marker,
                len: open.len,
                lang,
                indent: open.indent,
                source_line_start,
                committed_line_count,
                committed_code_bytes,
                resume_byte: sl.byte_start,
                resume_line: sl.line_no,
            });
        }
        if sl.line_no < last_line {
            if committed_line_count > 0 {
                committed_code_bytes += 1;
            }
            committed_code_bytes += if open.indent > 0 {
                stripped_len(sl.text, open.indent)
            } else {
                sl.text.len()
            };
            committed_line_count += 1;
            resume_line = sl.line_no + 1;
            resume_byte = src_lines[i + 1].byte_start;
        }
        i += 1;
    }

    Some(FenceCheckpoint {
        block_idx,
        marker: open.marker,
        len: open.len,
        lang,
        indent: open.indent,
        source_line_start,
        committed_line_count,
        committed_code_bytes,
        resume_byte,
        resume_line,
    })
}

fn build_list_checkpoint(
    block_idx: usize,
    list: &mut FormattedList,
    src_lines: &[SourceLine<'_>],
    start_line: usize,
    last_line: usize,
    fmt: &MarkdownFormatter,
    styles: &DocumentStyles,
) -> Option<ListCheckpoint> {
    let completed_items = list.items.len().checked_sub(1)?;
    let last_item_source_line = list.items[completed_items].source_line;
    if last_item_source_line < start_line {
        return None;
    }
    let last_marker_src = src_lines.get(last_item_source_line - start_line)?;
    let _ = parse_indented_list_line(last_marker_src.text)?;

    // Also attach an inline checkpoint if the last item is a single growing line.
    let active_single_line = if last_item_source_line == last_line
        && list.items[completed_items].content.len() == 1
        && let FormattedBlock::Lines(ls) = &mut list.items[completed_items].content[0]
        && ls.len() == 1
    {
        let (_, rest) = line_leading_columns(last_marker_src.text);
        let (_, _, item_text) = parse_list_marker(rest)?;
        let text_start_byte =
            last_marker_src.byte_start + (last_marker_src.text.len() - item_text.len());
        build_inline_checkpoint(item_text, &mut ls[0], fmt, styles).map(|inline| ActiveInlineLine {
            text_start_byte,
            line_start_byte: last_marker_src.byte_start,
            source_line: last_line,
            inline,
        })
    } else {
        None
    };

    (completed_items > 0 || active_single_line.is_some()).then_some(ListCheckpoint {
        block_idx,
        ordered: list.ordered,
        start: list.start,
        source_line_start: list.source_line_start,
        completed_items,
        last_item_byte: last_marker_src.byte_start,
        last_item_line: last_item_source_line,
        active_single_line,
    })
}

fn stripped_len(line: &str, columns: usize) -> usize {
    let mut col = 0usize;
    let mut byte_i = 0usize;
    for ch in line.chars() {
        let advance = match ch {
            ' ' => 1,
            '\t' => 4 - (col % 4),
            _ => break,
        };
        if col.saturating_add(advance) > columns {
            return col.saturating_add(advance).saturating_sub(columns)
                + (line.len() - (byte_i + ch.len_utf8()));
        }
        col += advance;
        byte_i += ch.len_utf8();
        if col >= columns {
            break;
        }
    }
    line.len() - byte_i
}

// ─── Resume paths ───────────────────────────────────────────────────────────

fn resume_paragraph(
    value: &str,
    prev_doc: &FormattedDocument,
    block_boundary: Option<BlockCheckpoint>,
    cp: &ParagraphCheckpoint,
    fmt: &MarkdownFormatter,
    styles: &DocumentStyles,
    capture_checkpoint: bool,
) -> Option<(FormattedDocument, Option<StreamCheckpoint>)> {
    let FormattedBlock::Lines(old_para) = prev_doc.blocks.get(cp.block_idx)? else {
        return None;
    };
    if cp.committed_lines > old_para.len() || cp.resume_byte > value.len() {
        return None;
    }

    // Fast path: single growing line with an inline checkpoint and no `\n` appended.
    if let Some(active) = &cp.active_line {
        let line_text = value.get(active.line_start_byte..)?;
        if !line_text.contains('\n') {
            if line_text
                .get(active.inline.cut_byte..)?
                .as_bytes()
                .contains(&b'\r')
            {
                return None;
            }
            let (spans, links, next_inline) =
                resume_inline(line_text, &active.inline, fmt, styles, capture_checkpoint);
            let mut para_lines = Vec::with_capacity(cp.committed_lines + 1);
            para_lines.extend_from_slice(&old_para[..cp.committed_lines]);
            para_lines.push(FormattedLine {
                spans,
                source_line: active.source_line,
                indent: 0,
                links,
            });
            let mut blocks = Vec::with_capacity(cp.block_idx + 1);
            blocks.extend_from_slice(&prev_doc.blocks[..cp.block_idx]);
            blocks.push(FormattedBlock::Lines(para_lines));

            let next = capture_checkpoint.then(|| StreamCheckpoint {
                block_boundary,
                tail: Some(TailCheckpoint::Paragraph(ParagraphCheckpoint {
                    active_line: next_inline.map(|inline| ActiveInlineLine {
                        text_start_byte: active.text_start_byte,
                        line_start_byte: active.line_start_byte,
                        source_line: active.source_line,
                        inline,
                    }),
                    ..*cp
                })),
            });
            return Some((FormattedDocument { blocks }, next));
        }

        // A `\n` arrived on the active line: if this was line 0 and it turned into a
        // table header, invalidate so we fall back to `block_boundary` or cold parse.
        let nl = line_text.find('\n')?;
        let first_line = &line_text[..nl];
        let second_line = line_text[nl + 1..].split('\n').next().unwrap_or("");
        if first_line.as_bytes().contains(&b'\r')
            || (cp.committed_lines == 0
                && looks_like_table_row(first_line)
                && looks_like_table_separator(second_line))
        {
            return None;
        }
        if !(looks_like_table_row(first_line) && looks_like_table_separator(second_line)) {
            // Finish the active line incrementally, then parse remaining lines via `parse_blocks`.
            let (spans, links, _) = resume_inline(first_line, &active.inline, fmt, styles, false);
            let mut committed = Vec::with_capacity(cp.committed_lines + 1);
            committed.extend_from_slice(&old_para[..cp.committed_lines]);
            committed.push(FormattedLine {
                spans,
                source_line: active.source_line,
                indent: 0,
                links,
            });
            return splice_paragraph_tail(
                value,
                prev_doc,
                block_boundary,
                cp.block_idx,
                committed,
                active.line_start_byte + nl + 1,
                active.source_line + 1,
                Some((active.source_line, first_line)),
                fmt,
                styles,
                capture_checkpoint,
            );
        }
    }

    if cp.committed_lines == 0 {
        return None;
    }
    splice_paragraph_tail(
        value,
        prev_doc,
        block_boundary,
        cp.block_idx,
        old_para[..cp.committed_lines].to_vec(),
        cp.resume_byte,
        cp.resume_line,
        None,
        fmt,
        styles,
        capture_checkpoint,
    )
}

#[allow(clippy::too_many_arguments)]
fn splice_paragraph_tail(
    value: &str,
    prev_doc: &FormattedDocument,
    block_boundary: Option<BlockCheckpoint>,
    block_idx: usize,
    mut committed: Vec<FormattedLine>,
    rest_byte: usize,
    rest_line: usize,
    extra_table_check: Option<(usize, &str)>,
    fmt: &MarkdownFormatter,
    styles: &DocumentStyles,
    capture_checkpoint: bool,
) -> Option<(FormattedDocument, Option<StreamCheckpoint>)> {
    record_parsed_bytes(value.len().saturating_sub(rest_byte));
    let src_lines = split_lines(value, rest_byte, rest_line);
    let pairs: Vec<(usize, &str)> = src_lines.iter().map(|l| (l.line_no, l.text)).collect();
    let mut parsed = parse_blocks(&pairs, fmt, styles);

    let committed_prefix_len = committed.len();
    let para_start_line = committed.first()?.source_line;
    if let Some(first) = parsed.first_mut()
        && matches!(first.kind, ParsedBlockKind::Paragraph { .. })
        && first.source_line == rest_line
    {
        if let FormattedBlock::Lines(more) = &mut first.block {
            committed.append(more);
            *more = committed;
            first.kind = ParsedBlockKind::Paragraph {
                ends_with_colon: lines_end_with_colon(more),
            };
            first.source_line = para_start_line;
        }
    } else {
        let ends_with_colon = lines_end_with_colon(&committed);
        parsed.insert(
            0,
            ParsedBlock {
                kind: ParsedBlockKind::Paragraph { ends_with_colon },
                block: FormattedBlock::Lines(committed),
                source_line: para_start_line,
            },
        );
    }

    let (mut blocks, next_boundary, last_kind) = space_tail_blocks(
        &prev_doc.blocks[..block_idx],
        None,
        parsed,
        fmt.spacing,
        &src_lines,
        rest_line,
    );
    let next_boundary = next_boundary.or(block_boundary);

    let next = capture_checkpoint
        .then(|| {
            // If `extra_table_check` is right before `last_line` and could still turn into
            // a table header, skip committing it by falling back cleanly.
            let last_line = src_lines.last().map_or(rest_line, |l| l.line_no);
            let table_risk = extra_table_check.is_some_and(|(ln, raw)| {
                ln + 1 == last_line
                    && looks_like_table_row(raw)
                    && src_lines
                        .last()
                        .is_some_and(|l| can_become_table_separator(l.text))
            });
            let mut tail = if table_risk && blocks.len() == block_idx + 1 {
                None
            } else {
                build_tail_checkpoint(&mut blocks, last_kind, &src_lines, rest_line, fmt, styles)
            };
            // If a new non-checkpointable block (such as an unterminated HR or table)
            // started immediately after our committed paragraph with no blank line,
            // retain the committed paragraph resume point so subsequent appends still
            // skip reparsing the earlier paragraph lines.
            if tail.is_none()
                && !table_risk
                && committed_prefix_len > 0
                && matches!(
                    blocks.get(block_idx),
                    Some(FormattedBlock::Lines(ls)) if ls.len() >= committed_prefix_len
                )
            {
                tail = Some(TailCheckpoint::Paragraph(ParagraphCheckpoint {
                    block_idx,
                    committed_lines: committed_prefix_len,
                    resume_byte: rest_byte,
                    resume_line: rest_line,
                    active_line: None,
                }));
            }
            (next_boundary.is_some() || tail.is_some()).then_some(StreamCheckpoint {
                block_boundary: next_boundary,
                tail,
            })
        })
        .flatten();

    Some((FormattedDocument { blocks }, next))
}

fn resume_fence(
    value: &str,
    prev_doc: &FormattedDocument,
    block_boundary: Option<BlockCheckpoint>,
    cp: &FenceCheckpoint,
    fmt: &MarkdownFormatter,
    styles: &DocumentStyles,
    capture_checkpoint: bool,
) -> Option<(FormattedDocument, Option<StreamCheckpoint>)> {
    let old_code = match prev_doc.blocks.get(cp.block_idx)? {
        FormattedBlock::CodeBlock(cb) => cb.code.as_ref(),
        FormattedBlock::Diagram(d) => d.source_code.as_ref(),
        _ => return None,
    };
    let committed_code = old_code.get(..cp.committed_code_bytes)?;
    let tail_str = value.get(cp.resume_byte..)?;
    record_parsed_bytes(tail_str.len());

    let open = FenceOpen {
        marker: cp.marker,
        len: cp.len,
        lang: cp.lang.as_deref(),
        indent: cp.indent,
    };
    let src_lines = split_lines(value, cp.resume_byte, cp.resume_line);
    let last_line = src_lines.last()?.line_no;

    let mut buf = String::with_capacity(committed_code.len() + tail_str.len() + 1);
    if cp.committed_line_count > 0 {
        buf.push_str(committed_code);
    }
    let mut has_any = cp.committed_line_count > 0;
    let mut committed_line_count = cp.committed_line_count;
    let mut committed_code_bytes = cp.committed_code_bytes;
    let mut next_resume_byte = cp.resume_byte;
    let mut next_resume_line = cp.resume_line;

    let mut fence_closed = false;
    let mut closed_on_last_line = false;
    let mut after_close_idx = src_lines.len();

    for (idx, sl) in src_lines.iter().enumerate() {
        if is_fence_close(sl.text, open) {
            fence_closed = true;
            closed_on_last_line = sl.line_no == last_line;
            if closed_on_last_line {
                next_resume_byte = sl.byte_start;
                next_resume_line = sl.line_no;
            }
            after_close_idx = idx + 1;
            break;
        }
        if has_any {
            buf.push('\n');
        }
        if cp.indent > 0 {
            push_stripped_leading_columns(&mut buf, sl.text, cp.indent);
        } else {
            buf.push_str(sl.text);
        }
        has_any = true;

        if sl.line_no < last_line {
            committed_line_count += 1;
            committed_code_bytes = buf.len();
            next_resume_line = sl.line_no + 1;
            next_resume_byte = src_lines[idx + 1].byte_start;
        }
    }

    let fence_block = build_fenced_block_from_code(
        cp.lang.clone(),
        Arc::<str>::from(buf),
        fence_closed,
        cp.source_line_start,
        fmt,
    );

    if !fence_closed || closed_on_last_line {
        let mut blocks = Vec::with_capacity(cp.block_idx + 1);
        blocks.extend_from_slice(&prev_doc.blocks[..cp.block_idx]);
        blocks.push(fence_block);
        let next = capture_checkpoint.then(|| StreamCheckpoint {
            block_boundary,
            tail: Some(TailCheckpoint::Fence(FenceCheckpoint {
                committed_line_count,
                committed_code_bytes,
                resume_byte: next_resume_byte,
                resume_line: next_resume_line,
                lang: cp.lang.clone(),
                ..*cp
            })),
        });
        return Some((FormattedDocument { blocks }, next));
    }

    // Permanently closed: reuse `parse_blocks` + `space_tail_blocks` for everything after!
    let mut prefix_blocks = Vec::with_capacity(cp.block_idx + 1);
    prefix_blocks.extend_from_slice(&prev_doc.blocks[..cp.block_idx]);
    let fence_kind = fenced_block_kind(&fence_block);
    let fence_end_line = last_visual_source_line(&fence_block).or(Some(cp.source_line_start));
    prefix_blocks.push(fence_block);

    let after_slice = &src_lines[after_close_idx..];
    let after_start = after_slice.first()?.line_no;
    let initial = BlockCheckpoint {
        byte: after_slice[0].byte_start,
        line: after_start,
        blocks: prefix_blocks.len(),
        previous: fence_kind,
        prev_end_line: fence_end_line,
        blank: None,
    };
    let pairs: Vec<(usize, &str)> = after_slice.iter().map(|l| (l.line_no, l.text)).collect();
    let parsed = parse_blocks(&pairs, fmt, styles);
    let has_after_content = parsed.iter().any(|p| p.kind != ParsedBlockKind::Blank);
    let (mut blocks, next_boundary, last_kind) = space_tail_blocks(
        &prefix_blocks,
        Some(initial),
        parsed,
        fmt.spacing,
        after_slice,
        after_start,
    );

    let next = capture_checkpoint.then(|| {
        let tail = has_after_content
            .then(|| {
                build_tail_checkpoint(
                    &mut blocks,
                    last_kind,
                    after_slice,
                    after_start,
                    fmt,
                    styles,
                )
            })
            .flatten();
        StreamCheckpoint {
            block_boundary: next_boundary,
            tail,
        }
    });

    Some((FormattedDocument { blocks }, next))
}

fn resume_list(
    value: &str,
    prev_doc: &FormattedDocument,
    block_boundary: Option<BlockCheckpoint>,
    cp: &ListCheckpoint,
    fmt: &MarkdownFormatter,
    styles: &DocumentStyles,
    capture_checkpoint: bool,
) -> Option<(FormattedDocument, Option<StreamCheckpoint>)> {
    let FormattedBlock::List(old_list) = prev_doc.blocks.get(cp.block_idx)? else {
        return None;
    };
    if cp.completed_items >= old_list.items.len() {
        return None;
    }

    // Fast path: single growing line inside the last list item with no `\n` appended.
    if let Some(active) = &cp.active_single_line {
        let item_text = value.get(active.text_start_byte..)?;
        if !item_text.contains('\n') {
            if item_text
                .get(active.inline.cut_byte..)?
                .as_bytes()
                .contains(&b'\r')
            {
                return None;
            }
            let (spans, links, next_inline) =
                resume_inline(item_text, &active.inline, fmt, styles, capture_checkpoint);
            let mut items = Vec::with_capacity(cp.completed_items + 1);
            items.extend_from_slice(&old_list.items[..cp.completed_items]);
            items.push(super::format::FormattedListItem {
                content: vec![FormattedBlock::Lines(vec![FormattedLine {
                    spans,
                    source_line: active.source_line,
                    indent: 0,
                    links,
                }])],
                source_line: active.source_line,
            });
            let mut blocks = Vec::with_capacity(cp.block_idx + 1);
            blocks.extend_from_slice(&prev_doc.blocks[..cp.block_idx]);
            blocks.push(FormattedBlock::List(FormattedList {
                ordered: cp.ordered,
                start: cp.start,
                items,
                source_line_start: cp.source_line_start,
            }));

            let next = capture_checkpoint.then(|| StreamCheckpoint {
                block_boundary,
                tail: Some(TailCheckpoint::List(ListCheckpoint {
                    active_single_line: next_inline.map(|inline| ActiveInlineLine {
                        text_start_byte: active.text_start_byte,
                        line_start_byte: active.line_start_byte,
                        source_line: active.source_line,
                        inline,
                    }),
                    ..*cp
                })),
            });
            return Some((FormattedDocument { blocks }, next));
        }
    }

    // General tight-list path: reuse `old_list.items[..completed_items]` and reparse
    // ONLY from `cp.last_item_byte` using the existing `parse_blocks` + `space_tail_blocks`!
    if cp.completed_items == 0 {
        return None;
    }
    record_parsed_bytes(value.len().saturating_sub(cp.last_item_byte));
    let src_lines = split_lines(value, cp.last_item_byte, cp.last_item_line);
    let pairs: Vec<(usize, &str)> = src_lines.iter().map(|l| (l.line_no, l.text)).collect();
    let mut parsed = parse_blocks(&pairs, fmt, styles);

    let first = parsed.first_mut()?;
    let FormattedBlock::List(tail_list) = &mut first.block else {
        return None;
    };
    if tail_list.ordered != cp.ordered {
        return None;
    }
    let mut merged = Vec::with_capacity(cp.completed_items + tail_list.items.len());
    merged.extend_from_slice(&old_list.items[..cp.completed_items]);
    merged.append(&mut tail_list.items);
    tail_list.items = merged;
    tail_list.start = cp.start;
    tail_list.source_line_start = cp.source_line_start;
    first.source_line = cp.source_line_start;

    let (mut blocks, next_boundary, last_kind) = space_tail_blocks(
        &prev_doc.blocks[..cp.block_idx],
        None,
        parsed,
        fmt.spacing,
        &src_lines,
        cp.last_item_line,
    );
    let next_boundary = next_boundary.or(block_boundary);

    let next = capture_checkpoint
        .then(|| {
            let mut tail = build_tail_checkpoint(
                &mut blocks,
                last_kind,
                &src_lines,
                cp.last_item_line,
                fmt,
                styles,
            );
            if tail.is_none()
                && cp.completed_items > 0
                && matches!(
                    blocks.get(cp.block_idx),
                    Some(FormattedBlock::List(l)) if l.items.len() > cp.completed_items
                )
            {
                tail = Some(TailCheckpoint::List(ListCheckpoint {
                    active_single_line: None,
                    ..*cp
                }));
            }
            (next_boundary.is_some() || tail.is_some()).then_some(StreamCheckpoint {
                block_boundary: next_boundary,
                tail,
            })
        })
        .flatten();

    Some((FormattedDocument { blocks }, next))
}

// ─── Single-line inline checkpointing (reusing existing `parse_inline`) ──────

/// Minimum newly-safe bytes before advancing an existing inline checkpoint.
const INLINE_ADVANCE_MIN_BYTES: usize = 64;

fn build_inline_checkpoint(
    text: &str,
    existing_line: &mut FormattedLine,
    fmt: &MarkdownFormatter,
    styles: &DocumentStyles,
) -> Option<InlineCheckpoint> {
    if text.len() < 16 || text.as_bytes().contains(&b'\r') {
        return None;
    }
    let (cut_byte, splits_text_event) = scan_safe_inline_cut(text, false, text)?;
    let (prefix_spans, prefix_links) =
        parse_inline(&text[..cut_byte], fmt, styles, Style::default());
    if prefix_spans.is_empty() {
        return None;
    }
    let prefix_rendered_bytes = prefix_spans.iter().map(|s| s.content.len()).sum();
    let cp = InlineCheckpoint {
        cut_byte,
        prefix_spans,
        prefix_links,
        prefix_rendered_bytes,
        splits_text_event,
    };
    // Share `cp.prefix_spans` allocations with the returned initial line immediately.
    let (tail_spans, tail_links, first_mergeable) =
        parse_inline_tail(&text[cut_byte..], fmt, styles);
    let (spans, links, _) = combine_inline_parts(&cp, tail_spans, tail_links, first_mergeable);
    existing_line.spans = spans;
    existing_line.links = links;
    Some(cp)
}

fn resume_inline(
    text: &str,
    cp: &InlineCheckpoint,
    fmt: &MarkdownFormatter,
    styles: &DocumentStyles,
    capture_checkpoint: bool,
) -> (Vec<Span>, Vec<FormattedLink>, Option<InlineCheckpoint>) {
    let tail = &text[cp.cut_byte..];
    if capture_checkpoint
        && tail.len() >= INLINE_ADVANCE_MIN_BYTES
        && let Some((advance_by, next_splits)) = scan_safe_inline_cut(tail, true, text)
        && advance_by >= INLINE_ADVANCE_MIN_BYTES / 2
    {
        // Advance checkpoint by parsing the newly safe chunk once, then the tiny tail.
        let (mid_spans, mid_links, mid_mergeable) =
            parse_inline_tail(&tail[..advance_by], fmt, styles);
        let (new_prefix_spans, new_prefix_links, new_rendered) =
            combine_inline_parts(cp, mid_spans, mid_links, mid_mergeable);
        let next_cp = InlineCheckpoint {
            cut_byte: cp.cut_byte + advance_by,
            prefix_spans: new_prefix_spans,
            prefix_links: new_prefix_links,
            prefix_rendered_bytes: new_rendered,
            splits_text_event: next_splits,
        };
        let (rem_spans, rem_links, rem_mergeable) =
            parse_inline_tail(&tail[advance_by..], fmt, styles);
        let (spans, links, _) = combine_inline_parts(&next_cp, rem_spans, rem_links, rem_mergeable);
        return (spans, links, Some(next_cp));
    }

    let (tail_spans, tail_links, first_mergeable) = parse_inline_tail(tail, fmt, styles);
    let (spans, links, _) = combine_inline_parts(cp, tail_spans, tail_links, first_mergeable);
    (spans, links, capture_checkpoint.then(|| cp.clone()))
}

fn parse_inline_tail(
    tail: &str,
    fmt: &MarkdownFormatter,
    styles: &DocumentStyles,
) -> (Vec<Span>, Vec<FormattedLink>, bool) {
    record_parsed_bytes(tail.len());
    let mut prefixed = String::with_capacity(1 + tail.len());
    prefixed.push('a');
    prefixed.push_str(tail);
    let (mut spans, mut links) = parse_inline(&prefixed, fmt, styles, Style::default());
    let first_mergeable = spans
        .first()
        .is_some_and(|s| s.content.len() > 1 && s.style == Style::default());
    strip_inline_prefix(&mut spans, &mut links, 1);
    (spans, links, first_mergeable)
}

fn combine_inline_parts(
    cp: &InlineCheckpoint,
    tail_spans: Vec<Span>,
    tail_links: Vec<FormattedLink>,
    first_mergeable: bool,
) -> (Vec<Span>, Vec<FormattedLink>, usize) {
    let mut spans = Vec::with_capacity(cp.prefix_spans.len() + tail_spans.len());
    spans.extend_from_slice(&cp.prefix_spans);
    let mut tail_rendered = 0usize;
    let mut iter = tail_spans.into_iter();
    if cp.splits_text_event
        && first_mergeable
        && let (Some(last), Some(first)) = (spans.last_mut(), iter.next())
    {
        tail_rendered += first.content.len();
        let mut joined = String::with_capacity(last.content.len() + first.content.len());
        joined.push_str(&last.content);
        joined.push_str(&first.content);
        last.content = Arc::from(joined);
    }
    for span in iter {
        tail_rendered += span.content.len();
        spans.push(span);
    }

    let mut links = Vec::with_capacity(cp.prefix_links.len() + tail_links.len());
    links.extend_from_slice(&cp.prefix_links);
    for mut link in tail_links {
        link.start = link.start.saturating_add(cp.prefix_rendered_bytes);
        link.end = link.end.saturating_add(cp.prefix_rendered_bytes);
        links.push(link);
    }
    (spans, links, cp.prefix_rendered_bytes + tail_rendered)
}

/// Scans `text` linearly to find the furthest provably-safe cut point
/// `(cut_byte, splits_text_event)` for incremental inline parsing.
///
/// Stops conservatively at any unclosed delimiter, nested syntax, ambiguous
/// Unicode flanking around delimiters, HTML tag, or unrecognized construct so
/// the prefix can never be retroactively reinterpreted by future appends.
fn scan_safe_inline_cut(text: &str, resuming: bool, full_line: &str) -> Option<(usize, bool)> {
    let bytes = text.as_bytes();
    if bytes.is_empty() || bytes.contains(&b'\r') {
        return None;
    }

    let mut i = 0usize;
    if !resuming {
        let (lead_cols, trimmed) = line_leading_columns(text);
        if lead_cols >= 4 || trimmed.is_empty() {
            return None;
        }
        i = bytes.len() - trimmed.len();
    }

    let mut plain_run_start = i;
    let mut best: Option<(usize, bool)> = None;
    let accept = |pos: usize| resuming || line_block_prefix_stable(full_line, pos);

    while i < bytes.len() {
        match bytes[i] {
            b'`' => {
                let Some(end) = scan_closed_code_span(bytes, i) else {
                    break;
                };
                if bytes[end] == b' ' && accept(end) {
                    best = Some((end, false));
                }
                i = end;
                plain_run_start = end;
            }
            b'*' | b'~' => {
                // Standalone operator surrounded by ASCII spaces is inert.
                if i > 0 && bytes[i - 1] == b' ' && bytes.get(i + 1) == Some(&b' ') {
                    i += 1;
                    plain_run_start = i;
                    continue;
                }
                let Some(end) = scan_simple_delimited(bytes, i, bytes[i]) else {
                    break;
                };
                if bytes[end] == b' ' && accept(end) {
                    best = Some((end, false));
                }
                i = end;
                plain_run_start = end;
            }
            b'_' => {
                // Intraword ASCII `snake_case` cannot open or close emphasis.
                if i > 0
                    && bytes[i - 1].is_ascii_alphanumeric()
                    && bytes.get(i + 1).is_some_and(u8::is_ascii_alphanumeric)
                {
                    i += 1;
                    plain_run_start = i;
                    continue;
                }
                let Some(end) = scan_simple_delimited(bytes, i, b'_') else {
                    break;
                };
                if bytes[end] == b' ' && accept(end) {
                    best = Some((end, false));
                }
                i = end;
                plain_run_start = end;
            }
            b'!' if bytes.get(i + 1) == Some(&b'[') => {
                let Some(end) = scan_simple_inline_link(bytes, i + 1) else {
                    break;
                };
                if bytes[end] == b' ' && accept(end) {
                    best = Some((end, false));
                }
                i = end;
                plain_run_start = end;
            }
            b'!' if i + 1 >= bytes.len() => break,
            b'[' => {
                let Some(end) = scan_simple_inline_link(bytes, i) else {
                    break;
                };
                if bytes[end] == b' ' && accept(end) {
                    best = Some((end, false));
                }
                i = end;
                plain_run_start = end;
            }
            b']' => break,
            b'<' => {
                if bytes.get(i + 1) == Some(&b' ') {
                    i += 1;
                    plain_run_start = i;
                } else {
                    break;
                }
            }
            b'\\' => {
                if let Some(&next) = bytes.get(i + 1)
                    && next.is_ascii_punctuation()
                {
                    i += 2;
                    plain_run_start = i;
                } else if bytes.get(i + 1) == Some(&b' ') {
                    i += 1;
                    plain_run_start = i;
                } else {
                    break;
                }
            }
            b'&' => {
                if bytes.get(i + 1) == Some(&b' ') {
                    i += 1;
                    plain_run_start = i;
                } else {
                    break;
                }
            }
            b' ' => {
                if i > plain_run_start
                    && text[..i]
                        .chars()
                        .next_back()
                        .is_some_and(|ch| !ch.is_whitespace() && ch != '\\')
                    && accept(i)
                {
                    best = Some((i, true));
                }
                i += 1;
            }
            _ => {
                let ch = text[i..].chars().next()?;
                let next_i = i + ch.len_utf8();
                // Allow spaceless/CJK alphanumeric cuts only when no space cut is
                // already close, keeping space cuts preferred when present.
                if i > plain_run_start
                    && next_i < bytes.len()
                    && ch.is_alphanumeric()
                    && best.is_none_or(|(b, _)| i.saturating_sub(b) >= 64)
                    && text[..i]
                        .chars()
                        .next_back()
                        .is_some_and(char::is_alphanumeric)
                    && accept(i)
                {
                    best = Some((i, true));
                }
                i = next_i;
            }
        }
    }

    best
}

fn scan_closed_code_span(bytes: &[u8], start: usize) -> Option<usize> {
    let mut n = 0usize;
    while start + n < bytes.len() && bytes[start + n] == b'`' {
        n += 1;
    }
    let mut j = start + n;
    while j < bytes.len() {
        if bytes[j] == b'`' {
            let mut m = 0usize;
            while j + m < bytes.len() && bytes[j + m] == b'`' {
                m += 1;
            }
            if m == n {
                let end = j + m;
                // Require at least one non-backtick byte after the closing run.
                return (end < bytes.len() && bytes[end] != b'`').then_some(end);
            }
            j += m;
        } else {
            j += 1;
        }
    }
    None
}

/// Scans a non-nested `*...*`, `**...**`, `~...~`, `~~...~~`, `_..._`, or
/// `__...__` span with strict ASCII flanking and plain body bytes.
fn scan_simple_delimited(bytes: &[u8], start: usize, delim: u8) -> Option<usize> {
    let mut n = 0usize;
    while start + n < bytes.len() && bytes[start + n] == delim {
        n += 1;
    }
    if n > 2 || (start > 0 && bytes[start - 1] != b' ') {
        return None;
    }
    let body_start = start + n;
    if !bytes.get(body_start).is_some_and(u8::is_ascii_alphanumeric) {
        return None;
    }

    let mut j = body_start;
    while j < bytes.len() {
        let b = bytes[j];
        if b == delim {
            let mut m = 0usize;
            while j + m < bytes.len() && bytes[j + m] == delim {
                m += 1;
            }
            let end = j + m;
            if m == n
                && j > body_start
                && bytes[j - 1].is_ascii_alphanumeric()
                && end < bytes.len()
                && (bytes[end] == b' '
                    || matches!(bytes[end], b'.' | b',' | b';' | b':' | b'!' | b'?' | b')'))
            {
                return Some(end);
            }
            return None;
        }
        if matches!(
            b,
            b'`' | b'*' | b'_' | b'~' | b'[' | b']' | b'<' | b'\\' | b'&' | b'\r'
        ) {
            return None;
        }
        j += 1;
    }
    None
}

/// Scans a simple non-nested inline link `[label](url)` starting at `[`.
fn scan_simple_inline_link(bytes: &[u8], open_bracket: usize) -> Option<usize> {
    let mut j = open_bracket + 1;
    while j < bytes.len() && bytes[j] != b']' {
        if matches!(
            bytes[j],
            b'`' | b'*' | b'_' | b'~' | b'[' | b'<' | b'\\' | b'&' | b'\r'
        ) {
            return None;
        }
        j += 1;
    }
    if j >= bytes.len() || bytes.get(j + 1) != Some(&b'(') {
        return None;
    }
    let mut k = j + 2;
    while k < bytes.len() && bytes[k] != b')' {
        let b = bytes[k];
        if b < 0x20
            || b == 0x7F
            || b.is_ascii_whitespace()
            || matches!(b, b'`' | b'<' | b'>' | b'(' | b'\\' | b'\r')
        {
            return None;
        }
        k += 1;
    }
    let end = k + 1;
    if k >= bytes.len() || end >= bytes.len() {
        return None;
    }
    if bytes[end] == b' ' || matches!(bytes[end], b'.' | b',' | b';' | b':' | b'!' | b'?') {
        Some(end)
    } else {
        None
    }
}

/// Ensures `full_line[..cut]` cannot flip block-level classification or
/// `needs_inline_prefix` on any single-line append.
fn line_block_prefix_stable(full_line: &str, cut: usize) -> bool {
    if cut == 0 || cut > full_line.len() || !full_line.is_char_boundary(cut) {
        return false;
    }
    let prefix = &full_line[..cut];
    let (lead_cols, trimmed) = line_leading_columns(prefix);
    if lead_cols > 0 || trimmed.is_empty() {
        return false;
    }
    if prefix
        .bytes()
        .all(|b| matches!(b, b' ' | b'\t' | b'-' | b'*' | b'_'))
    {
        return false;
    }
    match trimmed.as_bytes()[0] {
        b'<' | b'>' | b'`' | b'~' => false,
        b'[' => {
            let bytes = trimmed.as_bytes();
            let Some(close) = bytes[1..].iter().position(|&b| b == b']') else {
                return false;
            };
            bytes.get(close + 2).is_some_and(|&next| next != b':')
        }
        b'#' => !trimmed.bytes().all(|b| b == b'#'),
        b'-' | b'*' | b'+' => trimmed.len() >= 2,
        b'0'..=b'9' => {
            let digits = trimmed.bytes().take_while(u8::is_ascii_digit).count();
            trimmed.len() >= digits + 2
        }
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::Color;
    use crate::widgets::document_view::ContentFormatter;

    fn rich_styles() -> DocumentStyles {
        DocumentStyles {
            heading_styles: [Style::new().bold(); 6],
            code_inline_style: Style::new().fg(Color::Yellow),
            emphasis_style: Style::new().italic(),
            strong_style: Style::new().bold(),
            strikethrough_style: Style::new().fg(Color::DarkGray),
            link_style: Style::new().fg(Color::Cyan).underline(),
            ..DocumentStyles::default()
        }
    }

    fn assert_stream_matches_cold_chunks(
        fmt: &MarkdownFormatter,
        styles: &DocumentStyles,
        chunks: &[&str],
    ) {
        let mut source = String::new();
        let mut prev: Option<(FormattedDocument, StreamCheckpoint)> = None;
        for (step, chunk) in chunks.iter().enumerate() {
            source.push_str(chunk);
            let input = FormatInput {
                value: &source,
                content_type: Some("markdown"),
                document_styles: Some(styles),
            };
            let prefix = prev.as_ref().map(|(doc, cp)| (doc, cp));
            let (streamed, next_cp) = fmt.format_stream(input, prefix);
            let cold = fmt.format(input);
            assert_eq!(
                format!("{:?}", streamed.blocks),
                format!("{:?}", cold.blocks),
                "mismatch at step {step} after chunk {chunk:?}\nsource={source:?}"
            );
            prev = next_cp.map(|cp| (streamed, cp));
        }
    }

    fn assert_stream_matches_cold_by_char(
        fmt: &MarkdownFormatter,
        styles: &DocumentStyles,
        full: &str,
    ) {
        let mut source = String::new();
        let mut prev: Option<(FormattedDocument, StreamCheckpoint)> = None;
        for (step, ch) in full.chars().enumerate() {
            source.push(ch);
            let input = FormatInput {
                value: &source,
                content_type: Some("markdown"),
                document_styles: Some(styles),
            };
            let prefix = prev.as_ref().map(|(doc, cp)| (doc, cp));
            let (streamed, next_cp) = fmt.format_stream(input, prefix);
            let cold = fmt.format(input);
            assert_eq!(
                format!("{:?}", streamed.blocks),
                format!("{:?}", cold.blocks),
                "char-by-char mismatch at char {step} ({ch:?})\nsource={source:?}"
            );
            prev = next_cp.map(|cp| (streamed, cp));
        }
    }

    #[test]
    fn single_growing_long_paragraph_matches_cold_and_reduces_parse_work() {
        let fmt = MarkdownFormatter::default();
        let styles = rich_styles();

        let seed = "The quick brown fox jumps over the lazy dog with **bold** and `inline_code` and [a link](https://example.com/a_b) and snake_case_id. ".repeat(120);
        assert!(seed.len() > 15_000);

        let mut source = seed;
        let input0 = FormatInput {
            value: &source,
            content_type: Some("markdown"),
            document_styles: Some(&styles),
        };
        let (doc0, cp0) = fmt.format_stream(input0, None);
        let cp0 = cp0.expect("long paragraph should produce a checkpoint");
        let first_span_ptr = match &doc0.blocks[0] {
            FormattedBlock::Lines(lines) => lines[0].spans[0].content.clone(),
            other => panic!("expected paragraph, got {other:?}"),
        };

        let mut prev = (doc0, cp0);
        let deltas = [
            "appending plain words ",
            "with **strong",
            " text** and ",
            "`code_span",
            "` plus [docs",
            "](https://tui-lipan.dev) ",
            "and ~~strike~~ ",
            "and café 🌿 ",
            "tail end.",
        ];
        reset_stream_parse_metrics();
        for (step, delta) in deltas.iter().enumerate() {
            source.push_str(delta);
            let input = FormatInput {
                value: &source,
                content_type: Some("markdown"),
                document_styles: Some(&styles),
            };
            let (streamed, next_cp) = fmt.format_stream(input, Some((&prev.0, &prev.1)));
            let cold = fmt.format(input);
            assert_eq!(
                format!("{:?}", streamed.blocks),
                format!("{:?}", cold.blocks),
                "step {step}"
            );
            let FormattedBlock::Lines(lines) = &streamed.blocks[0] else {
                panic!("expected paragraph");
            };
            assert!(
                Arc::ptr_eq(&first_span_ptr, &lines[0].spans[0].content),
                "prefix span should stay shared at step {step}"
            );
            prev = (streamed, next_cp.expect("checkpoint should persist"));
        }

        let streamed_bytes = stream_parse_metrics();
        let cold_total_bytes = source.len() * deltas.len();
        assert!(
            streamed_bytes * 20 < cold_total_bytes,
            "expected >20x parse-byte reduction for growing paragraph: streamed={streamed_bytes}, cold_total={cold_total_bytes}"
        );
    }

    #[test]
    fn multiline_growing_paragraph_reuses_lines_and_handles_table_transition() {
        let styles = rich_styles();
        for spacing in [
            MarkdownSpacing::BALANCED,
            MarkdownSpacing::LOOSE,
            MarkdownSpacing::COMPACT,
        ] {
            let fmt = MarkdownFormatter::default().spacing(spacing);
            let mut source = (0..120)
                .map(|i| format!("Paragraph line {i} with **item{i}** and `code{i}`."))
                .collect::<Vec<_>>()
                .join("\n");
            source.push('\n');

            let input0 = FormatInput {
                value: &source,
                content_type: Some("markdown"),
                document_styles: Some(&styles),
            };
            let (doc0, cp0) = fmt.format_stream(input0, None);
            let line0_ptr = match &doc0.blocks[0] {
                FormattedBlock::Lines(lines) => lines[0].spans[0].content.clone(),
                other => panic!("expected paragraph, got {other:?}"),
            };
            let mut prev = (doc0, cp0.expect("multiline paragraph checkpoint"));

            reset_stream_parse_metrics();
            let chunks = [
                "Next line without pipe\n",
                "col_a | col_b\n",
                "---",
                " | ---\n",
                "1 | **val**\n",
                "\nAfter table:\n",
                "- bullet one\n",
            ];
            for (step, chunk) in chunks.iter().enumerate() {
                source.push_str(chunk);
                let input = FormatInput {
                    value: &source,
                    content_type: Some("markdown"),
                    document_styles: Some(&styles),
                };
                let (streamed, next_cp) = fmt.format_stream(input, Some((&prev.0, &prev.1)));
                let cold = fmt.format(input);
                assert_eq!(
                    format!("{:?}", streamed.blocks),
                    format!("{:?}", cold.blocks),
                    "spacing={spacing:?} step={step}"
                );
                let FormattedBlock::Lines(lines) = &streamed.blocks[0] else {
                    panic!("expected leading paragraph");
                };
                assert!(
                    Arc::ptr_eq(&line0_ptr, &lines[0].spans[0].content),
                    "line 0 should remain shared at step {step}"
                );
                prev = (streamed, next_cp.expect("checkpoint should persist"));
            }
            let parsed = stream_parse_metrics();
            assert!(
                parsed < 1024,
                "multiline paragraph appends should parse only tail bytes, got {parsed}"
            );
        }
    }

    #[test]
    fn tight_growing_list_reuses_completed_items_and_reduces_parse_work() {
        let styles = rich_styles();
        for (ordered, prefix_fmt) in [(false, "- "), (true, "5. ")] {
            for spacing in [
                MarkdownSpacing::BALANCED,
                MarkdownSpacing::LOOSE,
                MarkdownSpacing::COMPACT,
            ] {
                let fmt = MarkdownFormatter::default().spacing(spacing);
                let mut source = String::new();
                for i in 0..150 {
                    if ordered {
                        source
                            .push_str(&format!("{}. Entry {i} with `k{i}` and **v{i}**\n", 5 + i));
                    } else {
                        source
                            .push_str(&format!("{prefix_fmt}Entry {i} with `k{i}` and **v{i}**\n"));
                    }
                }
                let input0 = FormatInput {
                    value: &source,
                    content_type: Some("markdown"),
                    document_styles: Some(&styles),
                };
                let (doc0, cp0) = fmt.format_stream(input0, None);
                let item0_ptr = match &doc0.blocks[0] {
                    FormattedBlock::List(list) => match &list.items[0].content[0] {
                        FormattedBlock::Lines(lines) => lines[0].spans[0].content.clone(),
                        _ => panic!("expected lines"),
                    },
                    other => panic!("expected list, got {other:?}"),
                };
                let mut prev = (doc0, cp0.expect("list checkpoint"));

                reset_stream_parse_metrics();
                let chunks = [
                    if ordered {
                        "155. Growing "
                    } else {
                        "- Growing "
                    },
                    "single item with **bold** and ",
                    "[link](https://example.org) ",
                    "tail\n",
                    "    continuation line\n",
                    "    - nested child\n",
                    if ordered {
                        "156. Next item\n"
                    } else {
                        "- Next item\n"
                    },
                    "\nAfter list paragraph.",
                ];
                for (step, chunk) in chunks.iter().enumerate() {
                    source.push_str(chunk);
                    let input = FormatInput {
                        value: &source,
                        content_type: Some("markdown"),
                        document_styles: Some(&styles),
                    };
                    let (streamed, next_cp) = fmt.format_stream(input, Some((&prev.0, &prev.1)));
                    let cold = fmt.format(input);
                    assert_eq!(
                        format!("{:?}", streamed.blocks),
                        format!("{:?}", cold.blocks),
                        "ordered={ordered} spacing={spacing:?} step={step}"
                    );
                    let FormattedBlock::List(list) = &streamed.blocks[0] else {
                        panic!("expected list");
                    };
                    if ordered {
                        assert_eq!(list.start, 5);
                    }
                    let FormattedBlock::Lines(lines) = &list.items[0].content[0] else {
                        panic!("expected lines");
                    };
                    assert!(
                        Arc::ptr_eq(&item0_ptr, &lines[0].spans[0].content),
                        "item 0 should remain shared at step {step}"
                    );
                    prev = (streamed, next_cp.expect("checkpoint should persist"));
                }
                let parsed = stream_parse_metrics();
                assert!(
                    parsed < 1500,
                    "tight list appends should only parse trailing items, got {parsed}"
                );
            }
        }
    }

    #[test]
    fn single_growing_long_list_item_reuses_inline_prefix() {
        let fmt = MarkdownFormatter::default();
        let styles = rich_styles();
        let mut source = format!(
            "- {}",
            "Long bullet text with **bold** and `code` and [link](https://example.com). "
                .repeat(120)
        );
        let input0 = FormatInput {
            value: &source,
            content_type: Some("markdown"),
            document_styles: Some(&styles),
        };
        let (doc0, cp0) = fmt.format_stream(input0, None);
        let span0 = match &doc0.blocks[0] {
            FormattedBlock::List(list) => match &list.items[0].content[0] {
                FormattedBlock::Lines(lines) => lines[0].spans[0].content.clone(),
                _ => panic!("expected lines"),
            },
            _ => panic!("expected list"),
        };
        let mut prev = (doc0, cp0.expect("single-item list checkpoint"));

        reset_stream_parse_metrics();
        for chunk in ["more words ", "and **final** ", "tokens."] {
            source.push_str(chunk);
            let input = FormatInput {
                value: &source,
                content_type: Some("markdown"),
                document_styles: Some(&styles),
            };
            let (streamed, next_cp) = fmt.format_stream(input, Some((&prev.0, &prev.1)));
            let cold = fmt.format(input);
            assert_eq!(
                format!("{:?}", streamed.blocks),
                format!("{:?}", cold.blocks)
            );
            let FormattedBlock::List(list) = &streamed.blocks[0] else {
                panic!("expected list");
            };
            let FormattedBlock::Lines(lines) = &list.items[0].content[0] else {
                panic!("expected lines");
            };
            assert!(Arc::ptr_eq(&span0, &lines[0].spans[0].content));
            prev = (streamed, next_cp.expect("checkpoint"));
        }
        assert!(stream_parse_metrics() < 512);
    }

    #[test]
    fn single_growing_fence_and_transitions_match_cold_and_reduce_parse_work() {
        let styles = rich_styles();
        let fmt = MarkdownFormatter::default();
        let body = "fn compute(n: u32) -> u32 { n.wrapping_add(1) }\n".repeat(400);
        let mut source = format!("```rust\n{body}");

        let input0 = FormatInput {
            value: &source,
            content_type: Some("markdown"),
            document_styles: Some(&styles),
        };
        let (doc0, cp0) = fmt.format_stream(input0, None);
        let mut prev = (doc0, cp0.expect("fence checkpoint"));

        reset_stream_parse_metrics();
        // Stream code lines, partial closing fence, info string that REOPENS the fence,
        // real closing fence, and immediate following content without a blank line.
        let chunks = [
            "let a = 1;\n",
            "let b = 2;",
            " // comment\n",
            "`",
            "`",
            "`",
            // Appending `rust` turns closing ``` into an info-string line -> reopens fence!
            "rust\n",
            "let still_inside = true;\n",
            "``",
            "`",
            "\nAfter fence immediately.\n\nNext block.",
        ];
        for (step, chunk) in chunks.iter().enumerate() {
            source.push_str(chunk);
            let input = FormatInput {
                value: &source,
                content_type: Some("markdown"),
                document_styles: Some(&styles),
            };
            let (streamed, next_cp) = fmt.format_stream(input, Some((&prev.0, &prev.1)));
            let cold = fmt.format(input);
            assert_eq!(
                format!("{:?}", streamed.blocks),
                format!("{:?}", cold.blocks),
                "fence step {step} after {chunk:?}"
            );
            prev = (streamed, next_cp.expect("checkpoint should persist"));
        }

        let parsed = stream_parse_metrics();
        assert!(
            parsed < 512,
            "growing fence appends should only scan tail bytes, got {parsed}"
        );

        // Once permanently closed, appending to the following paragraph must reuse the
        // closed code block Arc without reparsing the 19 KiB fence.
        let closed_code_ptr = match &prev.0.blocks[0] {
            FormattedBlock::CodeBlock(cb) => cb.code.clone(),
            other => panic!("expected closed code block, got {other:?}"),
        };
        source.push_str(" More prose.");
        let input = FormatInput {
            value: &source,
            content_type: Some("markdown"),
            document_styles: Some(&styles),
        };
        let (streamed, _) = fmt.format_stream(input, Some((&prev.0, &prev.1)));
        let cold = fmt.format(input);
        assert_eq!(
            format!("{:?}", streamed.blocks),
            format!("{:?}", cold.blocks)
        );
        let FormattedBlock::CodeBlock(cb) = &streamed.blocks[0] else {
            panic!("expected code block");
        };
        assert!(Arc::ptr_eq(&closed_code_ptr, &cb.code));
    }

    #[test]
    fn mermaid_fence_close_reopen_and_close_transitions_match_cold() {
        let fmt = MarkdownFormatter::default();
        let styles = rich_styles();
        assert_stream_matches_cold_chunks(
            &fmt,
            &styles,
            &[
                "```mer",
                "maid\n",
                "flowchart TD\n",
                "A[Start] --> ",
                "B[End]\n",
                "``",
                "`",       // transitions to Diagram!
                "extra\n", // reopens back to CodeBlock!
                "```\n",   // invalid mermaid now -> stays CodeBlock!
            ],
        );
        assert_stream_matches_cold_chunks(
            &fmt,
            &styles,
            &[
                "```mermaid\nflowchart TD\n",
                "A[Start] --> B[End]\n",
                "```",
                "\n\nFollowing paragraph.",
            ],
        );
    }

    #[test]
    fn indented_and_nested_fence_transitions_match_cold() {
        let fmt = MarkdownFormatter::default();
        let styles = rich_styles();
        // Indented top-level fence with tab/space stripping + 4-backtick outer fence.
        assert_stream_matches_cold_chunks(
            &fmt,
            &styles,
            &[
                "  ````markdown\n",
                "  ```rust\n",
                "  let x = 1;\n",
                "  ```\n",
                "  ```",
                "`\n",
                "After indented fence.",
            ],
        );
        // Backtick in info string invalidates backtick fence back to paragraph.
        assert_stream_matches_cold_chunks(&fmt, &styles, &["```", "inline", " code", "```"]);
        // Unclosed list fence followed by blank line then less-indented sibling.
        assert_stream_matches_cold_chunks(
            &fmt,
            &styles,
            &["- first\n  ```rust\n  let x = 1;\n", "\n", "- second\n"],
        );
    }

    #[test]
    fn char_by_char_unicode_delimiters_links_escapes_and_ambiguities_match_cold() {
        let fmt = MarkdownFormatter::default();
        let styles = rich_styles();

        let cases = [
            // Combining marks, ZWJ emoji, non-breaking/zero-width/CJK spaces & punctuation.
            "Prefix plain words e\u{0301} and family 👨‍👩‍👧‍👦 and 「強調」*test* and café_bar _résumé_ a\u{00A0}b a\u{200B}*c* a\u{3000}*d* tail.",
            // Spaceless CJK long run transitioning into emphasis and links.
            "这是一段很长的中文段落用来测试没有空格时的流式增量解析以及后面的*斜体*和**粗体**还有[链接](https://example.com)结束。",
            // Retroactive precedence: code span & link outranking emphasis, code span outranking link.
            "Leading words *hello `` world* `` and *open [bracket* ](https://example.com) and [a](https://x/`y) ` end.",
            // Nested and asymmetric delimiters.
            "Intro words **bold *nested* text** and ***triple** closing* and ~~strike ~inner~ end~~ done.",
            // Entities, escapes, raw HTML, autolinks, images, trailing spaces.
            "Alpha &amp; beta \\*not italic\\* gamma <span class=\"x\">hi</span> <https://example.com> ![](https://example.com/a.png) foo![alt](b.png)   trailing.",
            // Link reference definition that later invalidates when extra text arrives.
            "[ref]: https://example.com extra text after ref def with **bold**.",
            // Indented code line + CRLF + Setext-like line.
            "    indented **not bold** `not code` line",
            "Regular paragraph line before\r\n---",
            // Paragraph turning into table on line 0!
            "First col | Second col with **bold** text\n--- | ---\n1 | 2",
            // List marker transitions & colon lead-ins.
            "Lead in:\n- first item\n  - nested a\n  - nested b\n- second item\n\n> quoted **line**\n\n---",
        ];

        for case in cases {
            assert_stream_matches_cold_by_char(&fmt, &styles, case);
        }
    }

    #[test]
    fn unterminated_line_after_table_absorbs_row_on_pipe_append() {
        let styles = rich_styles();
        let long_prefix = format!("{}\n\n", "Completed leading section prose. ".repeat(20));
        assert!(long_prefix.len() > 512);

        let spacings = [
            MarkdownSpacing::BALANCED,
            MarkdownSpacing::LOOSE,
            MarkdownSpacing::COMPACT,
            MarkdownSpacing {
                between_blocks: SourceSpacing::Always,
                ..MarkdownSpacing::BALANCED
            },
        ];

        for spacing in spacings {
            let fmt = MarkdownFormatter::default().spacing(spacing);

            // Split before first internal pipe right after header + separator.
            assert_stream_matches_cold_chunks(
                &fmt,
                &styles,
                &[
                    &format!("{long_prefix}Name | Status\n--- | ---\nThe next service name"),
                    " | online\n",
                    "Another service name",
                    " | degraded\n",
                ],
            );

            // Leading pipe only (no internal pipe yet) before first internal pipe arrives.
            assert_stream_matches_cold_chunks(
                &fmt,
                &styles,
                &[
                    &format!("{long_prefix}Name | Status\n--- | ---\n| leading pipe service"),
                    " | online |\n",
                ],
            );

            // Split before first internal pipe after an existing data row.
            assert_stream_matches_cold_chunks(
                &fmt,
                &styles,
                &[
                    &format!(
                        "{long_prefix}Name | Status\n--- | ---\nalpha | ok\nThe next service name"
                    ),
                    " | online\n",
                ],
            );

            // Potential unordered and ordered list items immediately after a table
            // must also be absorbed into the table once an internal pipe arrives.
            assert_stream_matches_cold_chunks(
                &fmt,
                &styles,
                &[
                    &format!("{long_prefix}Name | Status\n--- | ---\n- service item name"),
                    " | online\n",
                ],
            );
            assert_stream_matches_cold_chunks(
                &fmt,
                &styles,
                &[
                    &format!(
                        "{long_prefix}Name | Status\n--- | ---\nalpha | ok\n1. numbered service item"
                    ),
                    " | online\n",
                ],
            );

            // Blank line or terminated line after table must stay a separate paragraph.
            assert_stream_matches_cold_chunks(
                &fmt,
                &styles,
                &[
                    &format!("{long_prefix}Name | Status\n--- | ---\n\nThe next service name"),
                    " | online\n",
                ],
            );
            assert_stream_matches_cold_chunks(
                &fmt,
                &styles,
                &[
                    &format!("{long_prefix}Name | Status\n--- | ---\nThe next service name\n"),
                    " | online\n",
                ],
            );
        }
    }

    #[test]
    fn adjacent_block_dissolution_and_absorption_transitions_match_cold() {
        let styles = rich_styles();
        let fmt = MarkdownFormatter::default();
        let long_para = format!("{}\n", "Adjacent paragraph body line. ".repeat(20));
        assert!(long_para.len() > 512);

        // Table separator dissolving back into preceding paragraph.
        assert_stream_matches_cold_chunks(
            &fmt,
            &styles,
            &[&format!("{long_para}Name | Status\n--- | ---"), "x\nnext"],
        );

        // Horizontal rule dissolving back into preceding paragraph.
        assert_stream_matches_cold_chunks(
            &fmt,
            &styles,
            &[&format!("{long_para}---"), "x continues paragraph"],
        );

        // Unterminated opening backtick fence invalidated by backtick in info string.
        assert_stream_matches_cold_chunks(
            &fmt,
            &styles,
            &[&format!("{long_para}```inline code"), "``` continues"],
        );

        // Long numeric line after ordered list becoming the next ordered list item.
        let long_list: String = (0..25)
            .map(|i| format!("{}. Existing ordered item {i} body text\n", i + 1))
            .collect();
        assert!(long_list.len() > 512);
        assert_stream_matches_cold_chunks(
            &fmt,
            &styles,
            &[
                &format!("{long_list}123456789012345678"),
                ". absorbed ordered item\n",
            ],
        );

        // Table immediately after a long paragraph (no blank line) followed by
        // an unterminated line that gains an internal pipe.
        assert_stream_matches_cold_chunks(
            &fmt,
            &styles,
            &[
                &format!("{long_para}Name | Status\n--- | ---\nThe next service name"),
                " | online\n",
            ],
        );
    }

    #[test]
    #[ignore = "manual timing report for release measurements"]
    fn streaming_markdown_parse_speedup_report() {
        use std::hint::black_box;
        use std::time::Instant;

        let fmt = MarkdownFormatter::default();
        let styles = rich_styles();
        let cases: [(&str, String, &str); 3] = [
            (
                "long_paragraph_32k",
                "The quick brown fox jumps over the lazy dog with **bold**, `code`, and [link](https://example.org) and café 🌿. "
                    .repeat(280),
                "plus **more** and `tail` tokens ",
            ),
            (
                "tight_list_32k",
                (0..500)
                    .map(|i| {
                        format!("- Entry {i}: **status** `ok` see [doc](https://example.org/{i})\n")
                    })
                    .collect(),
                "- Entry next: **status** `ok` see [doc](https://example.org/next)\n",
            ),
            (
                "unfinished_fence_64k",
                format!(
                    "```rust\n{}",
                    "fn hello(n: u32) -> u32 { n.wrapping_add(42) }\n".repeat(1400)
                ),
                "let next = hello(42);\n",
            ),
        ];

        for (name, seed, delta) in cases {
            let steps = 32usize;
            let mut source = seed.clone();
            let init_input = FormatInput {
                value: &source,
                content_type: Some("markdown"),
                document_styles: Some(&styles),
            };
            let (doc0, cp0) = fmt.format_stream(init_input, None);
            let mut prev = (doc0, cp0.expect("checkpoint"));

            let mut cold_times = Vec::with_capacity(steps);
            let mut stream_times = Vec::with_capacity(steps);
            reset_stream_parse_metrics();
            let mut cold_bytes = 0usize;

            for _ in 0..steps {
                source.push_str(delta);
                let input = FormatInput {
                    value: &source,
                    content_type: Some("markdown"),
                    document_styles: Some(&styles),
                };
                cold_bytes += source.len();

                let t0 = Instant::now();
                let (streamed, next_cp) =
                    fmt.format_stream(black_box(input), Some((&prev.0, &prev.1)));
                stream_times.push(t0.elapsed().as_nanos());
                prev = (streamed, next_cp.expect("checkpoint"));

                let t1 = Instant::now();
                let cold = fmt.format(black_box(input));
                cold_times.push(t1.elapsed().as_nanos());
                black_box(cold);
            }
            let stream_bytes = stream_parse_metrics();
            cold_times.sort_unstable();
            stream_times.sort_unstable();
            let cold_us = cold_times[steps / 2] as f64 / 1_000.0;
            let stream_us = stream_times[steps / 2] as f64 / 1_000.0;
            println!(
                "{name}: cold_median={cold_us:.2}us stream_median={stream_us:.2}us speedup={:.2}x cold_bytes={cold_bytes} stream_bytes={stream_bytes}",
                cold_us / stream_us.max(0.001)
            );
        }
    }
}
