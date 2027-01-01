//! Adapter between byte-oriented syntax tokens and styled terminal spans.
use std::any::Any;
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;

use lipan_syntax::{Document, Highlighter, Kind, Language};
use rustc_hash::FxHasher;

use super::color::{
    TextAreaColorCache, TextAreaColorInput, TextAreaColorKey, TextAreaColorLines,
    TextAreaColorStrategy,
};
use crate::style::{Span, Style, SyntaxPalette, Theme};
use crate::widgets::{
    ContentFormatter, FormatInput, FormattedBlock, FormattedDocument, FormattedLine,
};

/// Incremental lexical coloring for editors, code blocks and diffs.
///
/// `LipanSyntax::default()` reads the widget's language or a Markdown fence tag.
/// Use [Self::new] to pin a language and [Self::palette] to override the app theme.
///
/// ```
/// use tui_lipan::{DocumentView, LipanSyntax, TextArea};
/// let editor = TextArea::new("fn main() {}").color_strategy(LipanSyntax::new("rust"));
/// let source = DocumentView::new("print(42)").formatter(LipanSyntax::new("python"));
/// ```
#[derive(Default, Clone, Debug, Hash)]
pub struct LipanSyntax {
    language: Option<Language>,
    palette: Option<Rc<SyntaxPalette>>,
}

impl LipanSyntax {
    /// Select a language ID or alias. Unknown names render as plain text.
    pub fn new(language: impl AsRef<str>) -> Self {
        Self {
            language: Some(Language::from_name(language.as_ref()).unwrap_or_default()),
            ..Self::default()
        }
    }

    /// Select by file name or extension and fall back to source detection.
    pub fn from_path(path: impl AsRef<std::path::Path>) -> Self {
        Self {
            language: Language::from_path(path),
            ..Self::default()
        }
    }

    /// Use explicit colors even under a theme provider.
    pub fn palette(mut self, palette: SyntaxPalette) -> Self {
        self.palette = Some(Rc::new(palette));
        self
    }

    pub(crate) fn inherits_theme(&self) -> bool {
        self.palette.is_none()
    }

    // A feed can have hundreds of documents using the same immutable strategy.
    // Keep only the last combination, comparing every field that affects coloring.
    pub(crate) fn themed(&self, palette: SyntaxPalette) -> Rc<Self> {
        thread_local! {
            static LAST: std::cell::RefCell<Option<Rc<LipanSyntax>>> = const { std::cell::RefCell::new(None) };
        }
        LAST.with_borrow_mut(|last| {
            if let Some(cached) = last
                && cached.language == self.language
                && cached.palette.as_deref() == Some(&palette)
            {
                return Rc::clone(cached);
            }
            let strategy = Rc::new(self.clone().palette(palette));
            *last = Some(Rc::clone(&strategy));
            strategy
        })
    }

    fn language(&self, input: TextAreaColorInput<'_>) -> Language {
        self.language
            .or_else(|| input.language.and_then(Language::from_name))
            .unwrap_or_else(|| Language::detect("", input.value))
    }

    fn key(&self) -> u64 {
        let mut h = FxHasher::default();
        std::any::TypeId::of::<Self>().hash(&mut h);
        self.hash(&mut h);
        h.finish()
    }

    pub(super) fn update_editor(
        &self,
        cache: &mut TextAreaColorCache,
        old: Option<TextAreaColorKey>,
        value: &Arc<str>,
        input: TextAreaColorInput<'_>,
    ) {
        let language = self.language(input);
        let (doc, refresh) = if let Some(doc) = &mut cache.lipan
            && doc.language() == language
            && old.map(|key| key.strategy_hash) == cache.key.map(|key| key.strategy_hash)
        {
            let old_len = doc.source().len();
            let change = doc.update(value.clone());
            if change.old.is_empty() && change.new.is_empty() {
                return;
            }
            let mut cursor = doc
                .highlighter_at(change.new.start)
                .unwrap_or_else(|| Highlighter::new(language));
            let palette = self.palette.as_deref().copied().unwrap_or_default();
            let refresh = if old_len == value.len() && change.old.len() == change.new.len() {
                change.new.clone()
            } else {
                change.new.start..doc.line_count()
            };
            cache.lines.splice(
                change.old,
                change
                    .new
                    .map(|i| styled_line(&mut cursor, doc.line(i).unwrap_or_default(), &palette)),
            );
            (doc, refresh)
        } else {
            let doc = cache
                .lipan
                .insert(Box::new(Document::new(language, value.clone())));
            cache.lines = self.highlight(input);
            let count = doc.line_count();
            (doc, 0..count)
        };
        // Reuse the document index and the renderer's existing buffers. Equal-size
        // edits preserve every offset after the changed rows.
        cache.line_starts.resize(doc.line_count(), 0);
        cache.line_lengths.resize(doc.line_count(), 0);
        for row in refresh {
            if let Some(range) = doc.line_range(row) {
                cache.line_starts[row] = range.start;
                cache.line_lengths[row] = range.len();
            }
        }
    }
}

fn style(kind: Kind, p: &SyntaxPalette) -> Style {
    match kind {
        Kind::Comment => p.comment,
        Kind::Keyword | Kind::Directive | Kind::Heading => p.keyword,
        Kind::String | Kind::Code | Kind::Regex => p.string,
        Kind::Number => p.number,
        Kind::Escape | Kind::Boolean | Kind::Constant => p.constant,
        Kind::Macro | Kind::Function | Kind::Link => p.function,
        Kind::Builtin => p.builtin,
        Kind::Type | Kind::Namespace => p.type_name,
        Kind::Variable | Kind::Property => p.variable,
        Kind::Parameter => p.parameter,
        Kind::Operator => p.operator,
        Kind::Tag => p.tag,
        Kind::Attribute => p.attribute,
        Kind::Emphasis => p.variable.italic(),
        Kind::Inserted => p.string,
        Kind::Deleted => p.operator,
        _ => Style::default(),
    }
}

// Merge touching spans of equal style before allocating their text.
fn styled_line(cursor: &mut Highlighter, line: &str, palette: &SyntaxPalette) -> Vec<Span> {
    let mut spans = Vec::new();
    let mut begin = 0;
    let mut current = Style::default();
    let mut append = |from: usize, next: Style| {
        if next != current {
            if from > begin {
                spans.push(Span::new(&line[begin..from]).style(current));
            }
            begin = from;
            current = next;
        }
    };
    let mut prior = 0;
    cursor.line(line, |token| {
        if prior < token.range.start {
            append(prior, Style::default());
        }
        append(token.range.start, style(token.kind, palette));
        prior = token.range.end;
    });
    if prior < line.len() {
        append(prior, Style::default());
    }
    spans.push(Span::new(&line[begin..]).style(current));
    spans
}

impl TextAreaColorStrategy for LipanSyntax {
    fn highlight(&self, input: TextAreaColorInput<'_>) -> TextAreaColorLines {
        let mut cursor = Highlighter::new(self.language(input));
        let palette = self.palette.as_deref().copied().unwrap_or_default();
        input
            .value
            .split('\n')
            .map(|line| styled_line(&mut cursor, line, &palette))
            .collect()
    }
    fn cache_key(&self) -> u64 {
        self.key()
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

impl ContentFormatter for LipanSyntax {
    fn format(&self, input: FormatInput<'_>) -> FormattedDocument {
        let lines = self.highlight(TextAreaColorInput {
            value: input.value,
            language: input.content_type,
            theme: None,
        });
        FormattedDocument {
            blocks: vec![FormattedBlock::Lines(
                lines
                    .into_iter()
                    .enumerate()
                    .map(|(source_line, spans)| FormattedLine {
                        source_line,
                        spans,
                        indent: 0,
                        links: Vec::new(),
                    })
                    .collect(),
            )],
        }
    }
    fn cache_key(&self) -> u64 {
        self.key()
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
    fn clone_box(&self) -> Box<dyn ContentFormatter> {
        Box::new(self.clone())
    }
    fn set_app_theme_if_absent(&mut self, theme: &Theme) {
        if self.inherits_theme() {
            self.palette = Some(Rc::new(theme.syntax));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_keys_and_markup_attributes_use_distinct_theme_roles() {
        let palette = SyntaxPalette {
            variable: Style::new().bold(),
            attribute: Style::new().italic(),
            ..Default::default()
        };
        for (language, value, expected) in [
            ("toml", "name = 1", palette.variable),
            ("html", "<p name='title'>", palette.attribute),
        ] {
            let lines = LipanSyntax::new(language)
                .palette(palette)
                .highlight(TextAreaColorInput {
                    value,
                    language: None,
                    theme: None,
                });
            assert_eq!(
                lines[0]
                    .iter()
                    .find(|span| span.content.as_ref() == "name")
                    .unwrap()
                    .style,
                expected
            );
        }
    }

    #[test]
    fn editor_restyles_multiline_edits_and_reuses_the_unaffected_tail() {
        let strategy: Rc<dyn TextAreaColorStrategy> = Rc::new(LipanSyntax::from_path("main.rs"));
        let mut cache = TextAreaColorCache::default();
        let mut tail = None;
        for (i, source) in [
            "let π = 3;\n\nlet name = \"🎶\";\n*/\nlast",
            "let π = 3;\n/*\nlet name = \"🎶\";\n*/\nlast",
            "let π = 3;\n/*\r\nmore\n\n*/\nlast",
            "let π = 3;\n/*\r\nmo\nre\n*/\nlast",
            "\nlast",
        ]
        .into_iter()
        .enumerate()
        {
            cache.update(Some(&strategy), &Arc::from(source), i as u64, None, None);
            let fresh = strategy.highlight(TextAreaColorInput {
                value: source,
                language: None,
                theme: None,
            });
            assert_eq!(cache.lines, fresh);
            let starts: Vec<_> = std::iter::once(0)
                .chain(source.match_indices('\n').map(|(i, _)| i + 1))
                .collect();
            assert_eq!(cache.line_starts, starts);
            assert_eq!(
                cache.line_lengths,
                source.split('\n').map(str::len).collect::<Vec<_>>()
            );
            for (row, expected) in cache.lines.iter().zip(source.split('\n')) {
                assert_eq!(
                    row.iter().map(|s| s.content.as_ref()).collect::<String>(),
                    expected
                );
            }
            let last = &cache.lines.last().unwrap()[0].content;
            assert!(Arc::ptr_eq(last, tail.get_or_insert_with(|| last.clone())));
        }
    }

    #[test]
    fn palette_and_language_invalidate_editor_styles() {
        let mut cache = TextAreaColorCache::default();
        let source: Arc<str> = "let π = 3;\n".into();
        let custom = SyntaxPalette {
            keyword: Style::new().bold(),
            ..Default::default()
        };
        let rust = LipanSyntax::new("rust");
        let first = rust.themed(SyntaxPalette::default());
        assert!(Rc::ptr_eq(&first, &rust.themed(SyntaxPalette::default())));
        let second = rust.themed(custom);
        assert_eq!(second.palette.as_deref(), Some(&custom));
        assert_eq!(first.palette.as_deref(), Some(&SyntaxPalette::default()));
        assert_ne!(
            LipanSyntax::default().themed(custom).language,
            second.language
        );
        for palette in [SyntaxPalette::default(), custom] {
            let strategy: Rc<dyn TextAreaColorStrategy> =
                Rc::new(LipanSyntax::default().palette(palette));
            cache.update(Some(&strategy), &source, 1, Some("rs"), None);
            assert_eq!(cache.lines[0][0].style, palette.keyword);
            assert_eq!(cache.lines[1], vec![Span::new("")]);
            cache.update(Some(&strategy), &source, 1, Some("plain"), None);
            assert_eq!(cache.lines[0], vec![Span::new("let π = 3;")]);
        }
        cache.update(None, &source, 1, None, None);
        assert!(cache.lipan.is_none());
    }
}
