//! Text prepared for painting. Styles here have already passed through theme resolution.

use std::borrow::Cow;

use unicode_width::UnicodeWidthStr;

use super::layout::Alignment;
use super::style::Style;

#[derive(Clone, Debug)]
pub(crate) struct Span<'a> {
    pub content: Cow<'a, str>,
    pub style: Style,
}

impl<'a> Span<'a> {
    pub(crate) fn styled(content: impl Into<Cow<'a, str>>, style: Style) -> Self {
        Self {
            content: content.into(),
            style,
        }
    }

    pub(crate) fn raw(content: impl Into<Cow<'a, str>>) -> Self {
        Self::styled(content, Style::default())
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Line<'a> {
    pub spans: Vec<Span<'a>>,
    pub style: Style,
    pub alignment: Option<Alignment>,
}

impl<'a> From<Vec<Span<'a>>> for Line<'a> {
    fn from(spans: Vec<Span<'a>>) -> Self {
        Self {
            spans,
            ..Self::default()
        }
    }
}

impl<'a> From<Span<'a>> for Line<'a> {
    fn from(span: Span<'a>) -> Self {
        Self::from(vec![span])
    }
}

impl<'a> From<&'a str> for Line<'a> {
    fn from(content: &'a str) -> Self {
        Self::from(Span::raw(content))
    }
}

impl Line<'_> {
    pub(crate) fn alignment(mut self, alignment: Alignment) -> Self {
        self.alignment = Some(alignment);
        self
    }

    pub(crate) fn width(&self) -> usize {
        self.spans.iter().map(|s| s.content.width()).sum()
    }
}

/// Most labels already own their spans. Avoid allocating a second vector
/// just to draw a single row.
pub(crate) enum Text<'a> {
    One(Line<'a>),
    Many(Vec<Line<'a>>),
}

impl Default for Text<'_> {
    fn default() -> Self {
        Self::Many(Vec::new())
    }
}

impl<'a> From<Vec<Line<'a>>> for Text<'a> {
    fn from(lines: Vec<Line<'a>>) -> Self {
        Self::Many(lines)
    }
}

impl<'a> From<Line<'a>> for Text<'a> {
    fn from(line: Line<'a>) -> Self {
        Self::One(line)
    }
}

impl<'a> From<Span<'a>> for Text<'a> {
    fn from(span: Span<'a>) -> Self {
        Self::One(Line::from(span))
    }
}

impl From<String> for Text<'_> {
    fn from(content: String) -> Self {
        Self::from(Span::raw(content))
    }
}

impl<'a> From<&'a str> for Text<'a> {
    fn from(content: &'a str) -> Self {
        if content.contains('\n') {
            Self::Many(content.lines().map(Line::from).collect())
        } else {
            Self::One(Line::from(content))
        }
    }
}
