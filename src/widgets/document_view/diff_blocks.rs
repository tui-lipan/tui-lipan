//! DiffView's patch alignment and color strategy inside the document's own
//! scroll, selection and wrapping model. No nested input or scroll owner.

#[cfg(not(any(feature = "syntax-syntect", feature = "syntax-lipan")))]
use std::rc::Rc;

use super::FormattedCodeBlock;
use super::node::{DocumentViewNode, DocumentVisualLine, VisualLineKind, span_width};
use crate::style::{Length, Span, Style};
use crate::utils::text::wrap_preformatted_spans_for_budgets;
use crate::widgets::diff_view::{
    DiffColorStrategy, DiffDataConfig, DiffLineKind, DiffPane, DiffRender, DiffViewMode,
    cached_patch_diff_data, checked_hunk_counts,
};
use crate::widgets::{TextAreaColorInput, TextAreaColorStrategy};

pub(super) struct Fences<'a> {
    view: &'a DocumentViewNode,
    source: Vec<&'a str>,
    mode: DiffViewMode,
}

struct Line {
    spans: Vec<Span>,
    style: Style,
    number: Option<(usize, Style)>,
}

enum Row {
    Full(Line),
    Pair(Line, Line),
}

impl<'a> Fences<'a> {
    pub(super) fn new(view: &'a DocumentViewNode) -> Option<Self> {
        let mode = view.diff_block_mode?;
        Some(Self {
            view,
            source: view.value.split('\n').collect(),
            mode,
        })
    }

    fn highlight(&self, render: &DiffRender, pane: DiffPane, language: Option<&str>) -> Vec<Line> {
        let palette = self.view.doc_styles.diff_palette;
        #[cfg(any(feature = "syntax-syntect", feature = "syntax-lipan"))]
        let base = self.view.code_syntax_strategy.clone();
        #[cfg(not(any(feature = "syntax-syntect", feature = "syntax-lipan")))]
        let base: Option<Rc<dyn TextAreaColorStrategy>> = None;
        let strategy = DiffColorStrategy::new(render.clone(), base, palette, false, false);
        let highlighted = strategy.highlight(TextAreaColorInput {
            value: &render.raw_text,
            language,
            theme: None,
        });
        render
            .lines
            .iter()
            .zip(highlighted)
            .map(|(line, mut spans)| {
                let style = self
                    .view
                    .doc_styles
                    .code_block_style
                    .patch(palette.line_style(line.kind));
                let marker = match line.kind {
                    DiffLineKind::Added => "+",
                    DiffLineKind::Removed => "-",
                    DiffLineKind::Context => " ",
                    _ => "",
                };
                spans.insert(
                    0,
                    Span::new(marker)
                        .style(palette.marker_style(line.kind, style).unwrap_or(style)),
                );
                Line {
                    spans,
                    style,
                    number: match pane {
                        DiffPane::Left => line.old_line,
                        DiffPane::Right => line.new_line,
                        DiffPane::Unified => line.new_line.or(line.old_line),
                    }
                    .map(|n| {
                        (
                            n,
                            palette.line_number_style(line.kind, style).unwrap_or(style),
                        )
                    }),
                }
            })
            .collect()
    }

    // Only enhance patches that round-trip. DiffView deliberately tolerates
    // partial input, but a document must never silently drop malformed rows.
    fn rows(&self, code: &str, split: bool) -> Option<Vec<Row>> {
        let mut rows = Vec::new();
        let mut lines = code.split('\n').peekable();
        let mut language = None;
        let mut saw_change = false;
        let mut saw_hunk = false;
        while let Some(line) = lines.peek().copied() {
            if let Some(path) = line
                .strip_prefix("--- ")
                .or_else(|| line.strip_prefix("+++ "))
            {
                let path = path.split('\t').next()?.trim_matches('"');
                if path != "/dev/null" {
                    language = std::path::Path::new(path)
                        .extension()
                        .and_then(|ext| ext.to_str());
                }
            }
            if line.starts_with("diff --git ") {
                language = None;
            }
            let header = line.starts_with("@@ ");
            if header
                || line.starts_with("--- ")
                || line.starts_with("+++ ")
                || line.starts_with("diff --git ")
                || line.starts_with("index ")
                || line.starts_with("new file mode ")
                || line.starts_with("deleted file mode ")
            {
                lines.next();
                let style = self.view.doc_styles.code_block_style;
                rows.push(Row::Full(Line {
                    spans: vec![
                        Span::new(line).style(self.view.doc_styles.diff_palette.patch_header),
                    ],
                    style,
                    number: None,
                }));
                if !header {
                    continue;
                }
            }
            let mut patch = String::new();
            let counts = if header {
                saw_hunk = true;
                patch.push_str(line);
                patch.push('\n');
                Some(checked_hunk_counts(line)?)
            } else if saw_hunk {
                return None;
            } else {
                None
            };
            let mut body = Vec::new();
            let (mut old, mut new) = (0, 0);
            while counts != Some((old, new))
                && let Some(row) = lines.next()
            {
                match row.as_bytes().first()? {
                    b'+' => {
                        new += 1;
                        saw_change = true;
                    }
                    b'-' => {
                        old += 1;
                        saw_change = true;
                    }
                    b' ' => {
                        old += 1;
                        new += 1;
                    }
                    _ => return None,
                }
                patch.push_str(row);
                patch.push('\n');
                body.push(row);
            }
            if body.is_empty() || counts.is_some_and(|expected| expected != (old, new)) {
                return None;
            }
            let data = cached_patch_diff_data(patch.into(), DiffDataConfig::default());
            if data.unified.lines.len() != body.len()
                || data.unified.lines.iter().zip(body).any(|(parsed, raw)| {
                    let marker = match parsed.kind {
                        DiffLineKind::Added => '+',
                        DiffLineKind::Removed => '-',
                        DiffLineKind::Context => ' ',
                        _ => return true,
                    };
                    raw.strip_prefix(marker) != Some(&*parsed.text)
                })
            {
                return None;
            }
            if split {
                let left = self.highlight(&data.left, DiffPane::Left, language);
                let right = self.highlight(&data.right, DiffPane::Right, language);
                rows.extend(left.into_iter().zip(right).map(|(a, b)| Row::Pair(a, b)));
            } else {
                rows.extend(
                    self.highlight(&data.unified, DiffPane::Unified, language)
                        .into_iter()
                        .map(Row::Full),
                );
            }
        }
        saw_change.then_some(rows)
    }

    pub(super) fn layout(
        &self,
        block: &FormattedCodeBlock,
        target: u16,
        inset: u16,
        right: u16,
        indent: u16,
    ) -> Option<(Vec<DocumentVisualLine>, u16)> {
        if !super::format_markdown::closed_fence(&self.source, block) {
            return None;
        }
        let split = self.mode == DiffViewMode::Split
            && target.saturating_sub(inset.saturating_add(right)) >= 24;
        let rows = self.rows(&block.code, split)?;
        let (width, gutter) = self.dimensions(&rows, split, target, inset.saturating_add(right));
        let inner = width.saturating_sub(inset).saturating_sub(right);
        let mut lines = Vec::with_capacity(rows.len());
        let split_row = |spans| DocumentVisualLine {
            kind: VisualLineKind::SourceBlockRow {
                spans,
                source_text: Some(block.code.clone()),
            },
            source_line: block.source_line_start,
        };
        for (index, row) in rows.into_iter().enumerate() {
            let source_line = block.source_line_start + index;
            match row {
                Row::Full(line) => {
                    let mut number = line.number_span(gutter);
                    let style = line.style;
                    for spans in line.wrap(inner.saturating_sub(gutter)) {
                        if split {
                            let mut painted = vec![Span::new(" ".repeat(indent as usize))];
                            append_cell(&mut painted, spans, style, inset, None, width);
                            lines.push(split_row(painted));
                        } else {
                            lines.push(DocumentVisualLine {
                                source_line,
                                kind: VisualLineKind::CodeLine {
                                    spans,
                                    block_style: style,
                                    indent_cols: indent,
                                    left_inset: inset + gutter,
                                    rect_width: width,
                                    number: number.take().map(Box::new),
                                },
                            });
                        }
                    }
                }
                Row::Pair(left, right_line) => {
                    let lwidth = (inner - 1) / 2;
                    let rwidth = inner - 1 - lwidth;
                    let mut lnum = left.number_span(gutter);
                    let mut rnum = right_line.number_span(gutter);
                    let (ls, rs) = (left.style, right_line.style);
                    let mut lrows = left.wrap(lwidth - gutter).into_iter();
                    let mut rrows = right_line.wrap(rwidth - gutter).into_iter();
                    while lrows.len() + rrows.len() > 0 {
                        let mut spans = vec![Span::new(" ".repeat(indent as usize))];
                        append_cell(
                            &mut spans,
                            lrows.next().unwrap_or_default(),
                            ls,
                            inset + gutter,
                            lnum.take(),
                            lwidth + inset,
                        );
                        spans.push(Span::new("│").style(self.view.doc_styles.table_border_style));
                        append_cell(
                            &mut spans,
                            rrows.next().unwrap_or_default(),
                            rs,
                            gutter,
                            rnum.take(),
                            rwidth + right,
                        );
                        lines.push(split_row(spans));
                    }
                }
            }
        }
        Some((lines, width))
    }

    fn dimensions(&self, rows: &[Row], split: bool, target: u16, insets: u16) -> (u16, u16) {
        let mut max_number = None;
        let mut natural = 0u16;
        for row in rows {
            let width = match row {
                Row::Full(line) => {
                    max_number = max_number.max(line.line_number());
                    span_width(&line.spans)
                }
                Row::Pair(a, b) => {
                    max_number = max_number.max(a.line_number()).max(b.line_number());
                    span_width(&a.spans)
                        .max(span_width(&b.spans))
                        .saturating_mul(2)
                        .saturating_add(1)
                }
            };
            natural = natural.max(width);
        }
        let mut gutter = max_number
            .filter(|_| self.view.diff_block_line_numbers)
            .map_or(0, |n| n.to_string().len() as u16 + 1);
        let panes = if split { 2 } else { 1 };
        let natural = natural
            .saturating_add(insets)
            .saturating_add(gutter * panes);
        let width = if self.view.code_block_width == Length::Auto {
            if self.view.wrap {
                target.min(natural)
            } else {
                natural
            }
        } else if !self.view.wrap {
            target.max(natural)
        } else {
            target
        };
        let inner = width.saturating_sub(insets);
        if inner / panes < gutter + 4 {
            gutter = 0;
        }
        (width, gutter)
    }
}

impl Line {
    fn line_number(&self) -> Option<usize> {
        self.number.map(|(n, _)| n)
    }

    fn number_span(&self, width: u16) -> Option<Span> {
        let digits = width.checked_sub(1)? as usize;
        let (n, style) = self.number?;
        Some(Span::new(format!("{n:>digits$} ")).style(style))
    }

    fn wrap(self, budget: u16) -> Vec<Vec<Span>> {
        if span_width(&self.spans) <= budget {
            vec![self.spans]
        } else {
            wrap_preformatted_spans_for_budgets(&self.spans, budget.max(1), budget.max(1))
        }
    }
}

fn append_cell(
    out: &mut Vec<Span>,
    spans: Vec<Span>,
    style: Style,
    inset: u16,
    number: Option<Span>,
    width: u16,
) {
    let blank = usize::from(inset) - number.as_ref().map_or(0, |n| n.content.len());
    let trailing = width
        .saturating_sub(inset)
        .saturating_sub(span_width(&spans));
    out.push(Span::new(" ".repeat(blank)).style(style));
    out.extend(number);
    out.extend(spans.into_iter().map(|mut span| {
        span.style = style.patch(span.style);
        span
    }));
    out.push(Span::new(" ".repeat(trailing as usize)).style(style));
}
