//! The editor owns its latest spans. Restore the parser before the first
//! changed line and stop once the unchanged suffix has the same incoming state.
use super::*;
use crate::widgets::TextAreaColorCache;
use syntect::highlighting::{HighlightIterator, HighlightState, Highlighter};
use syntect::parsing::{ParseState, ScopeStack};

#[derive(Clone, Debug, Eq, PartialEq)]
struct Language {
    parse: ParseState,
    highlight: HighlightState,
}

impl Language {
    fn new(syntax: &SyntaxReference, highlighter: &Highlighter<'_>) -> Self {
        Self {
            parse: ParseState::new(syntax),
            highlight: HighlightState::new(highlighter, ScopeStack::new()),
        }
    }

    fn tokenize(
        &mut self,
        line: &str,
        syntax_set: &SyntaxSet,
        highlighter: &Highlighter<'_>,
        mut emit: impl FnMut(syntect::highlighting::Style, &str),
    ) -> bool {
        let Ok(ops) = self.parse.parse_line(line, syntax_set) else {
            return false;
        };
        for (style, text) in HighlightIterator::new(&mut self.highlight, &ops, line, highlighter) {
            emit(style, text);
        }
        true
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Fence {
    ch: char,
    count: usize,
    inner: Option<Language>,
    rust: bool,
}

impl Fence {
    // Delimiters and unknown languages use the outer Markdown grammar.
    fn language<'a>(
        slot: &'a mut Option<Self>,
        line: &str,
        set: &SyntaxSet,
        highlighter: &Highlighter<'_>,
    ) -> Option<(&'a mut Language, bool)> {
        let text = line.trim_end_matches('\n');
        if let Some(fence) = slot.as_ref() {
            if is_fence_close(text, fence.ch, fence.count) {
                *slot = None;
                return None;
            }
            let fence = slot.as_mut()?;
            return Some((fence.inner.as_mut()?, fence.rust));
        }
        let (ch, count, tag) = parse_fence_open(text)?;
        let syntax = tag.and_then(|name| {
            set.find_syntax_by_token(&name)
                .or_else(|| set.find_syntax_by_name(&name))
        });
        *slot = Some(Self {
            ch,
            count,
            inner: syntax.map(|s| Language::new(s, highlighter)),
            rust: syntax.is_some_and(is_rust_syntax),
        });
        None
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct State {
    outer: Language,
    fence: Option<Fence>,
}

pub(super) struct Parser<'a> {
    strategy: &'a SyntectStrategy,
    highlighter: Highlighter<'a>,
    plain: Option<Paint>,
    rust: bool,
    markdown: bool,
    state: State,
}

impl<'a> Parser<'a> {
    pub(super) fn new(
        strategy: &'a SyntectStrategy,
        syntax: &SyntaxReference,
        theme: &'a SyntectTheme,
    ) -> Self {
        let highlighter = Highlighter::new(theme);
        let outer = Language::new(syntax, &highlighter);
        Self {
            strategy,
            highlighter,
            plain: plain_fg_from_theme(theme),
            rust: is_rust_syntax(syntax),
            markdown: is_markdown_syntax(syntax),
            state: State { outer, fence: None },
        }
    }

    pub(super) fn line(&mut self, line: &str) -> Vec<Span> {
        if line.is_empty() {
            return vec![Span::new("")];
        }
        let set = &self.strategy.syntax_set;
        let mut active = &mut self.state.outer;
        let mut rust = self.rust;
        if self.markdown
            && let Some((inner, inner_rust)) =
                Fence::language(&mut self.state.fence, line, set, &self.highlighter)
        {
            // Advance both grammars. Only the inner tokens are visible.
            active.tokenize(line, set, &self.highlighter, |_, _| {});
            active = inner;
            rust = inner_rust;
        }

        let mut spans = Vec::new();
        if !active.tokenize(line, set, &self.highlighter, |style, text| {
            spans.push(Span::new(text).style(self.strategy.syntect_style(style)));
        }) {
            spans.push(Span::new(line.strip_suffix('\n').unwrap_or(line)));
        } else if line.ends_with('\n') {
            strip_trailing_newline(&mut spans);
        }
        if rust && let Some(palette) = self.strategy.effective_syntax_palette() {
            apply_rust_semantic_fallbacks(&mut spans, palette, self.plain);
        }
        spans
    }
}

#[derive(Clone, Debug, Default)]
pub(in crate::widgets::text_area) struct EditorCache {
    source: Arc<str>,
    // Parser state immediately before the indexed line. Sorted by line.
    points: Vec<(usize, Rc<State>)>,
}

// Compare whole rows including the line ending. Adding a final newline can
// change the grammar's end-of-line match even if displayed text is identical.
fn rows<'a>(
    source: &'a str,
    starts: &'a [usize],
) -> impl DoubleEndedIterator<Item = &'a str> + ExactSizeIterator + Clone {
    starts.iter().enumerate().map(move |(i, &start)| {
        let end = starts.get(i + 1).copied().unwrap_or(source.len());
        &source[start..end]
    })
}

impl SyntectStrategy {
    pub(in crate::widgets::text_area) fn update_editor(
        &self,
        cache: &mut TextAreaColorCache,
        value: &Arc<str>,
        input: TextAreaColorInput<'_>,
        prior_starts: &[usize],
    ) {
        let starts = &cache.line_starts;
        let Some(theme) = self.resolve_theme(input) else {
            cache.syntax = None;
            cache.lines = plain_lines(value);
            return;
        };
        let mut parser = Parser::new(self, self.resolve_syntax(input), &theme);
        let next = rows(value, starts);
        let old = cache.syntax.get_or_insert_with(Default::default);
        let mut points = std::mem::take(&mut old.points);
        let mut suffix = Vec::new();
        let mut start = 0;
        if !old.source.is_empty() {
            let prior = rows(&old.source, prior_starts);
            let shared = prior
                .clone()
                .zip(next.clone())
                .take_while(|(a, b)| a == b)
                .count();
            let tail = prior
                .skip(shared)
                .rev()
                .zip(next.clone().skip(shared).rev())
                .take_while(|(a, b)| a == b)
                .count();
            // The common tail may have moved after a line insertion or deletion.
            let prefix_end = points.partition_point(|(index, _)| *index <= shared);
            for (index, state) in points.drain(prefix_end..) {
                let from_end = cache.lines.len() - index;
                if from_end <= tail {
                    suffix.push((starts.len() - from_end, state));
                }
            }
            if let Some((index, state)) = points.last() {
                start = *index;
                parser.state = state.as_ref().clone();
            }
        }
        // Trade a little replay on large files for a bounded checkpoint count.
        const TARGET_CHECKPOINTS: usize = 256;
        let stride = 16.max(starts.len().div_ceil(TARGET_CHECKPOINTS));
        let mut suffix = suffix.into_iter().peekable();
        let mut updated = Vec::new();
        let mut end = cache.lines.len();
        for (index, line) in next.enumerate().skip(start) {
            if let Some((_, saved)) = suffix.next_if(|(at, _)| *at == index)
                && *saved == parser.state
            {
                end -= starts.len() - index;
                points.push((index, saved));
                points.extend(suffix);
                break;
            }
            if index >= points.last().map_or(0, |(at, _)| *at) + stride {
                points.push((index, Rc::new(parser.state.clone())));
            }
            updated.push(parser.line(line));
        }
        if start == 0 && end == cache.lines.len() {
            cache.lines = updated;
        } else {
            cache.lines.splice(start..end, updated);
        }
        // Repeated insertions can bring two checkpoints close at a splice.
        let mut last = 0;
        points.retain(|(index, _)| {
            if *index - last < stride / 2 {
                return false;
            }
            last = *index;
            true
        });
        old.points = points;
        old.source = value.clone();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shifted_lines_follow_multiline_and_fenced_state_until_it_converges() {
        let mut cache = TextAreaColorCache::default();
        let strategy: Rc<dyn TextAreaColorStrategy> =
            Rc::new(SyntectStrategy::default().syntax_palette(AppTheme::default().syntax));
        let body = "fn café() { let x = 1; }\r\n".repeat(37);
        let base = format!("{body}\n{body}\n{body}");
        let mut check = |language, value: &str| {
            let input = TextAreaColorInput {
                value,
                language: Some(language),
                theme: None,
            };
            cache.update(
                Some(&strategy),
                &Arc::from(value),
                hash_str(value),
                input.language,
                None,
            );
            let fresh = strategy.highlight(input);
            assert_eq!(cache.lines.len(), fresh.len());
            for (i, (actual, expected)) in cache.lines.iter().zip(&fresh).enumerate() {
                assert_eq!(actual, expected, "line {i} of {language}");
            }
        };
        check("rs", &base);
        check("rs", &format!("{body}/*\n{body}*/\n{body}"));
        check("rs", &format!("{body}/*\n{body}\n{body}"));
        check("rs", base.trim_end());
        check("rs", &base);
        check("md", &base);
        check("md", &format!("```rust\n{body}/*\n{body}```\n{body}"));
        check("md", &format!("```rust\n{body}\n{body}```\n{body}"));
        check("md", &format!("```rust\n{body}\n{body}``\n{body}"));
        check("md", "");
    }

    #[test]
    fn reconfiguring_a_warm_strategy_restyles_unchanged_text() {
        let initial = SyntectStrategy::default();
        let input = TextAreaColorInput {
            value: "fn greeting() {}",
            language: Some("rs"),
            theme: None,
        };
        let original = initial.highlight(input);
        let changed = initial.default_theme("Dracula");
        let themed = changed.highlight(input);
        assert_ne!(original, themed);
        let with_bg = changed.use_background(true).highlight(input);
        assert!(with_bg[0].iter().any(|span| span.style.bg.is_some()));
    }
}
