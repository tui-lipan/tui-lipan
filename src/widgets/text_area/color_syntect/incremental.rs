//! The editor owns its latest spans. Restore the parser before the first
//! changed line and stop once the unchanged suffix has the same incoming state.
use super::*;
use crate::widgets::TextAreaColorCache;
use crate::widgets::text_area::color::TextAreaColorKey;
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

// Markdown measurement and display can use different strategy instances.
// Hold weak identities for the Rc addresses in cache_key() so the allocator
// cannot reuse them while a checkpoint is live, even for custom syntax sets.
struct Stream {
    strategy: u64,
    language: Option<Arc<str>>,
    _syntax_set: std::rc::Weak<SyntaxSet>,
    _theme_set: std::rc::Weak<ThemeSet>,
    _custom: Vec<std::rc::Weak<SyntectTheme>>,
    source: Arc<str>,
    lines: TextAreaColorLines,
    // State before the final (possibly empty) line. A new chunk can finish
    // a token, change a line-ending match or turn a trailing CR into CRLF.
    complete: usize,
    state: State,
}

thread_local! {
    static STREAMS: RefCell<Vec<Stream>> = const { RefCell::new(Vec::new()) };
}

impl SyntectStrategy {
    pub(crate) fn highlight_fence(
        &self,
        value: &Arc<str>,
        language: Option<&str>,
    ) -> TextAreaColorLines {
        let input = TextAreaColorInput {
            value,
            language,
            theme: None,
        };
        // Short snippets share the ordinary exact-match cache. For long
        // fences replace the previous revision instead of retaining every
        // prefix. Bound the total source size and number of live parsers.
        const MAX_BYTES: usize = 2 << 20;
        if !(4096..=MAX_BYTES).contains(&value.len()) {
            return self.highlight(input);
        }
        let strategy = self.cache_key();
        let prior = STREAMS.with(|streams| {
            let mut streams = streams.borrow_mut();
            let index = streams.iter().rposition(|old| {
                strategy == old.strategy
                    && language == old.language.as_deref()
                    && value.starts_with(old.source.as_ref())
            })?;
            Some(streams.remove(index))
        });
        if let Some(old) = &prior
            && old.source.len() == value.len()
        {
            let lines = old.lines.clone();
            STREAMS.with(|streams| streams.borrow_mut().extend(prior));
            return lines;
        }

        let Some(theme) = self.resolve_theme(input) else {
            return plain_lines(value);
        };
        let mut parser = Parser::new(self, self.resolve_syntax(input), &theme);
        let mut stream = prior.unwrap_or_else(|| Stream {
            strategy,
            language: language.map(Arc::from),
            _syntax_set: Rc::downgrade(&self.syntax_set),
            _theme_set: Rc::downgrade(&self.theme_set),
            _custom: self.custom_themes.values().map(Rc::downgrade).collect(),
            source: value.clone(),
            lines: Vec::new(),
            complete: 0,
            state: parser.state.clone(),
        });
        stream.lines.pop();
        parser.state = stream.state;
        let suffix = &value[stream.complete..];
        let end = suffix.rfind('\n').map_or(0, |i| i + 1);
        let (finished, last) = suffix.split_at(end);
        stream
            .lines
            .extend(LinesWithEndings::from(finished).map(|row| parser.line(row)));
        stream.complete += end;
        stream.state = parser.state.clone();
        stream.lines.push(parser.line(last));

        stream.source = value.clone();
        let result = stream.lines.clone();
        STREAMS.with(|streams| {
            let mut streams = streams.borrow_mut();
            streams.push(stream);
            while streams.len() > 16
                || streams.iter().map(|s| s.source.len()).sum::<usize>() > MAX_BYTES
            {
                streams.remove(0);
            }
        });
        result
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

/// Rows shared with the previous text at the start and at the end.
fn common_rows(
    prior: &str,
    prior_starts: &[usize],
    next: &str,
    starts: &[usize],
) -> (usize, usize) {
    let prior = rows(prior, prior_starts);
    let next = rows(next, starts);
    let shared = prior
        .clone()
        .zip(next.clone())
        .take_while(|(a, b)| a == b)
        .count();
    let tail = prior
        .skip(shared)
        .rev()
        .zip(next.skip(shared).rev())
        .take_while(|(a, b)| a == b)
        .count();
    (shared, tail)
}

fn same_config(old: TextAreaColorKey, new: TextAreaColorKey) -> bool {
    old.strategy_hash == new.strategy_hash
        && old.language_hash == new.language_hash
        && old.theme_hash == new.theme_hash
}

// Recently replaced documents, for switching between tabs or remounting an
// editor. Entries are moved in and out, never cloned, and never hold
// intermediate revisions of a document being edited.
const RECENT_DOCUMENTS: usize = 8;
const RECENT_BYTES: usize = 8 << 20;

struct Recent {
    key: TextAreaColorKey,
    lines: TextAreaColorLines,
    editor: Box<EditorCache>,
}

thread_local! {
    static RECENT: RefCell<Vec<Recent>> = const { RefCell::new(Vec::new()) };
}

fn stash(cache: &mut TextAreaColorCache, key: Option<TextAreaColorKey>) {
    let Some(editor) = cache.syntax.take() else {
        return;
    };
    let len = editor.source.len();
    let Some(key) = key.filter(|_| len > 0 && len <= RECENT_BYTES) else {
        return;
    };
    let lines = std::mem::take(&mut cache.lines);
    // Ignore thread teardown and reentrant drops.
    let _ = RECENT.try_with(|recent| {
        let Ok(mut recent) = recent.try_borrow_mut() else {
            return;
        };
        recent.retain(|entry| entry.key != key || entry.editor.source != editor.source);
        recent.push(Recent { key, lines, editor });
        let mut bytes: usize = recent.iter().map(|entry| entry.editor.source.len()).sum();
        while recent.len() > RECENT_DOCUMENTS || bytes > RECENT_BYTES {
            bytes -= recent.remove(0).editor.source.len();
        }
    });
}

/// Keep the cache's rows for a later return to the same text.
pub(in crate::widgets::text_area) fn stash_recent(cache: &mut TextAreaColorCache) {
    stash(cache, cache.key);
}

fn take_recent(
    key: TextAreaColorKey,
    value: &Arc<str>,
) -> Option<(TextAreaColorLines, Box<EditorCache>)> {
    RECENT
        .try_with(|recent| {
            let mut recent = recent.try_borrow_mut().ok()?;
            let index = recent
                .iter()
                .rposition(|entry| entry.key == key && entry.editor.source == *value)?;
            let entry = recent.remove(index);
            Some((entry.lines, entry.editor))
        })
        .ok()
        .flatten()
}

impl SyntectStrategy {
    pub(in crate::widgets::text_area) fn update_editor(
        &self,
        cache: &mut TextAreaColorCache,
        old_key: Option<TextAreaColorKey>,
        value: &Arc<str>,
        input: TextAreaColorInput<'_>,
        prior_starts: &[usize],
    ) {
        let Some(key) = cache.key else {
            return;
        };
        if let Some((lines, editor)) = take_recent(key, value) {
            stash(cache, old_key);
            cache.lines = lines;
            cache.syntax = Some(editor);
            return;
        }
        // Edit in place while at least half of the rows survive. Otherwise
        // this is another document: keep the old one and parse from scratch.
        let reuse = old_key
            .filter(|old| same_config(*old, key))
            .and(cache.syntax.as_deref())
            .map(|old| common_rows(&old.source, prior_starts, value, &cache.line_starts))
            .filter(|(shared, tail)| (shared + tail) * 2 >= cache.line_starts.len());
        let (shared, tail) = reuse.unwrap_or_else(|| {
            stash(cache, old_key);
            cache.syntax = None;
            cache.lines.clear();
            (0, 0)
        });

        let starts = &cache.line_starts;
        let Some(theme) = self.resolve_theme(input) else {
            cache.syntax = None;
            cache.lines = plain_lines(value);
            return;
        };
        let mut parser = Parser::new(self, self.resolve_syntax(input), &theme);
        let old = cache.syntax.get_or_insert_with(Default::default);
        let mut points = std::mem::take(&mut old.points);
        let mut suffix = Vec::new();
        // The common tail may have moved after a line insertion or deletion.
        let prefix_end = points.partition_point(|(index, _)| *index <= shared);
        for (index, state) in points.drain(prefix_end..) {
            let from_end = cache.lines.len() - index;
            if from_end <= tail {
                suffix.push((starts.len() - from_end, state));
            }
        }
        let mut start = 0;
        if let Some((index, state)) = points.last() {
            start = *index;
            parser.state = state.as_ref().clone();
        }
        // Trade a little replay on large files for a bounded checkpoint count.
        const TARGET_CHECKPOINTS: usize = 256;
        let stride = 16.max(starts.len().div_ceil(TARGET_CHECKPOINTS));
        let mut suffix = suffix.into_iter().peekable();
        let mut updated = Vec::new();
        let mut end = cache.lines.len();
        for (index, line) in rows(value, starts).enumerate().skip(start) {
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
    fn streaming_code_reuses_complete_rows_and_matches_a_fresh_parser() {
        let strategy = SyntectStrategy::default();
        let rust = Some("rs");
        let mut source = "fn café() { let x = 1; }\r\n".repeat(165);
        source.push_str("/* still open\ninside");
        let mut first = None;
        for chunk in [
            "",
            " */ let raw = r#",
            "\"λ\r",
            "\nend\"#;\n",
            "let x = 2;",
            "",
        ] {
            source.push_str(chunk);
            let actual = strategy.highlight_fence(&Arc::from(source.as_str()), rust);
            let initial = first.get_or_insert_with(|| actual[0][0].content.clone());
            assert!(Arc::ptr_eq(initial, &actual[0][0].content));
            let expected = strategy.highlight(TextAreaColorInput {
                value: &source,
                language: rust,
                theme: None,
            });
            assert_eq!(actual, expected);
        }

        let code = Arc::from(source.as_str());
        let themed = strategy
            .clone()
            .default_theme("Dracula")
            .highlight_fence(&code, rust);
        let plain = strategy.highlight_fence(&code, None);
        let original = strategy.highlight_fence(&code, rust);
        assert_ne!(themed[0], original[0]);
        assert_ne!(plain[0], original[0]);
        source.replace_range(..2, "//");
        let changed = strategy.highlight_fence(&Arc::from(source), rust);
        assert_ne!(changed[0], original[0]);
    }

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
    fn returning_to_a_recent_document_reuses_its_rows_within_the_bound() {
        let strategy: Rc<dyn TextAreaColorStrategy> = Rc::new(SyntectStrategy::default());
        let update = |cache: &mut TextAreaColorCache, value: &Arc<str>, language| {
            cache.update(
                Some(&strategy),
                value,
                hash_str(value),
                Some(language),
                None,
            );
            cache.lines[0][0].content.clone()
        };
        let doc = |text: &str| Arc::<str>::from(text.repeat(40));
        let (a, b, c) = (doc("fn a() {}\n"), doc("let b = 2;\n"), doc("# C\n"));
        let mut cache = TextAreaColorCache::default();
        let first_a = update(&mut cache, &a, "rs");
        let first_b = update(&mut cache, &b, "rs");
        update(&mut cache, &c, "md");
        // Same language and another language each keep the replaced document.
        assert!(Arc::ptr_eq(&first_a, &update(&mut cache, &a, "rs")));
        assert!(Arc::ptr_eq(&first_b, &update(&mut cache, &b, "rs")));
        // A remounted editor finds the rows of the dropped one.
        drop(cache);
        let mut cache = TextAreaColorCache::default();
        assert!(Arc::ptr_eq(&first_b, &update(&mut cache, &b, "rs")));
        for i in 0..RECENT_DOCUMENTS {
            update(&mut cache, &Arc::from(format!("fn f{i}() {{}}")), "rs");
        }
        assert!(!Arc::ptr_eq(&first_a, &update(&mut cache, &a, "rs")));
        let input = TextAreaColorInput {
            value: &a,
            language: Some("rs"),
            theme: None,
        };
        assert_eq!(cache.lines, strategy.highlight(input));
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
