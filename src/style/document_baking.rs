//! Internal document-oriented theme baking.

use std::any::TypeId;
use std::cell::{OnceCell, RefCell};
use std::rc::Rc;

use crate::core::element::{Element, ElementKind};
use crate::style::Theme;
#[cfg(feature = "diff-view")]
use crate::style::ThemeRole;
#[cfg(feature = "diff-view")]
use crate::style::resolve::resolve_slot;
use crate::widgets::DocumentStyles;
use crate::widgets::document_view::DocumentStyleSource;

type CachedThemeDocStyles = (
    crate::style::DocumentPalette,
    crate::style::DiffPalette,
    crate::style::FileIconPalette,
    Rc<DocumentStyles>,
);

const THEME_DOC_STYLES_CACHE_CAP: usize = 4;

thread_local! {
    static THEME_DOC_STYLES_CACHE: RefCell<Vec<CachedThemeDocStyles>> = const { RefCell::new(Vec::new()) };
}

/// Resolve and cache the inherited [`DocumentStyles`] for `theme`.
///
/// `apply_document_styles(&mut DocumentStyles::default(), theme)` only depends on
/// `theme.document`, `theme.diff`, and `theme.file_icons`. Caching the resulting
/// `Rc<DocumentStyles>` avoids allocating ~3 KiB per frame in steady-state views
/// while still reacting immediately to theme switches and nested `ThemeProvider`s.
fn resolved_theme_document_styles(theme: &Theme) -> Rc<DocumentStyles> {
    THEME_DOC_STYLES_CACHE.with(|cache| {
        let mut entries = cache.borrow_mut();
        if let Some(pos) = entries.iter().position(|(doc, diff, icons, _)| {
            *doc == theme.document && *diff == theme.diff && *icons == theme.file_icons
        }) {
            if pos > 0 {
                entries[..=pos].rotate_right(1);
            }
            return Rc::clone(&entries[0].3);
        }

        let mut styles = DocumentStyles::default();
        apply_document_styles(&mut styles, theme);
        let styles = Rc::new(styles);
        if entries.len() == THEME_DOC_STYLES_CACHE_CAP {
            entries.pop();
        }
        entries.insert(
            0,
            (
                theme.document,
                theme.diff,
                theme.file_icons,
                Rc::clone(&styles),
            ),
        );
        styles
    })
}

/// Apply the remaining render-time theme carve-out to document-oriented content.
///
/// Regular widget styles are resolved by renderers. This pass intentionally only
/// reaches document/syntax/diff/content-formatter state that still needs an app
/// theme before rendering, recursing through element containers and preserving
/// nested [`crate::widgets::ThemeProvider`] scoping.
pub(crate) fn apply_document_theme_carve_out(theme: &Theme, mut el: Element) -> Element {
    apply_document_theme_carve_out_in_place(theme, &OnceCell::new(), &mut el);
    el
}

fn apply_document_theme_carve_out_in_place(
    theme: &Theme,
    inherited: &OnceCell<Rc<DocumentStyles>>,
    el: &mut Element,
) {
    match &mut el.kind {
        ElementKind::DocumentView(dv) => (dv.dispatch.apply_theme)(dv, theme, inherited),
        ElementKind::TextArea(_text_area) => {
            #[cfg(any(feature = "syntax-syntect", feature = "syntax-lipan"))]
            apply_text_area_syntax_theme(_text_area, theme);
            #[cfg(feature = "diff-view")]
            apply_diff_text_area_theme(_text_area, theme);
        }
        ElementKind::ThemeProvider(tp) => {
            apply_document_theme_carve_out_in_place(&tp.theme, &OnceCell::new(), &mut tp.child);
        }
        other => {
            for child in other.children_mut() {
                apply_document_theme_carve_out_in_place(theme, inherited, child);
            }
        }
    }
}

pub(crate) fn apply_document_theme(
    dv: &mut crate::widgets::DocumentView,
    theme: &Theme,
    inherited: &OnceCell<Rc<DocumentStyles>>,
) {
    match &mut dv.doc_styles {
        DocumentStyleSource::Theme => {
            // Scope sharing to this walk, and reuse the cached resolved
            // `Rc<DocumentStyles>` across frames when the theme's document
            // palettes have not changed.
            let styles = inherited.get_or_init(|| resolved_theme_document_styles(theme));
            dv.doc_styles = DocumentStyleSource::Resolved(Rc::clone(styles));
        }
        DocumentStyleSource::Overrides(styles) => {
            let mut styles = std::mem::take(styles);
            apply_document_styles(Rc::make_mut(&mut styles), theme);
            dv.doc_styles = DocumentStyleSource::Resolved(styles);
        }
        DocumentStyleSource::Exact(_) | DocumentStyleSource::Resolved(_) => {}
    }
    apply_document_content_formatter_theme(dv, theme);
    #[cfg(any(feature = "syntax-syntect", feature = "syntax-lipan"))]
    apply_document_syntax_theme(dv, theme);
    #[cfg(feature = "diff-view")]
    apply_diff_document_theme(dv, theme);
}

/// Patch widget-local style shortcuts over the theme's document styles.
fn apply_document_styles(styles: &mut DocumentStyles, theme: &Theme) {
    let themed = DocumentStyles::from_theme(theme);
    for (slot, default_slot) in styles
        .heading_styles
        .iter_mut()
        .zip(themed.heading_styles.iter())
    {
        *slot = default_slot.patch(*slot);
    }
    styles.code_inline_style = themed.code_inline_style.patch(styles.code_inline_style);
    styles.code_block_style = themed.code_block_style.patch(styles.code_block_style);
    styles.code_block_header_style = themed
        .code_block_header_style
        .patch(styles.code_block_header_style);
    styles.emphasis_style = themed.emphasis_style.patch(styles.emphasis_style);
    styles.strong_style = themed.strong_style.patch(styles.strong_style);
    styles.strikethrough_style = themed.strikethrough_style.patch(styles.strikethrough_style);
    styles.link_style = themed.link_style.patch(styles.link_style);
    styles.blockquote_bar_style = themed
        .blockquote_bar_style
        .patch(styles.blockquote_bar_style);
    styles.table_border_style = themed.table_border_style.patch(styles.table_border_style);
    styles.table_header_style = themed.table_header_style.patch(styles.table_header_style);
    styles.hr_style = themed.hr_style.patch(styles.hr_style);
    styles.list_item_style = themed.list_item_style.patch(styles.list_item_style);
    styles.list_enumeration_style = themed
        .list_enumeration_style
        .patch(styles.list_enumeration_style);
    styles.diagram_node_fill_style = themed
        .diagram_node_fill_style
        .patch(styles.diagram_node_fill_style);
    styles.diagram_node_border_style = themed
        .diagram_node_border_style
        .patch(styles.diagram_node_border_style);
    styles.diagram_node_label_style = themed
        .diagram_node_label_style
        .patch(styles.diagram_node_label_style);
    styles.diagram_edge_style = themed.diagram_edge_style.patch(styles.diagram_edge_style);
    styles.diagram_muted_style = themed.diagram_muted_style.patch(styles.diagram_muted_style);
    if styles.diff_palette == crate::style::DiffPalette::default() {
        styles.diff_palette = themed.diff_palette;
    }
    if styles.file_icons == crate::style::FileIconPalette::default() {
        styles.file_icons = themed.file_icons;
    }
}

fn apply_document_content_formatter_theme(dv: &mut crate::widgets::DocumentView, theme: &Theme) {
    let Some(formatter_rc) = dv.formatter.as_mut() else {
        return;
    };
    // Built-in MarkdownFormatter and PlainFormatter leave `set_app_theme_if_absent`
    // as a no-op. Skip the copy-on-write clone so shared default formatters stay shared.
    let tid = formatter_rc.as_any().type_id();
    #[cfg(feature = "markdown")]
    if tid == TypeId::of::<crate::widgets::MarkdownFormatter>() {
        return;
    }
    if tid == TypeId::of::<crate::widgets::PlainFormatter>() {
        return;
    }
    if std::rc::Rc::get_mut(formatter_rc).is_none() {
        *formatter_rc = std::rc::Rc::from(formatter_rc.clone_box());
    }
    let Some(fmt) = std::rc::Rc::get_mut(formatter_rc) else {
        return;
    };
    fmt.set_app_theme_if_absent(theme);
}

#[cfg(any(feature = "syntax-syntect", feature = "syntax-lipan"))]
fn apply_text_area_syntax_theme(text_area: &mut crate::widgets::TextArea, theme: &Theme) {
    if let Some(strategy) = text_area.color_strategy.as_mut() {
        apply_strategy_theme(strategy, theme);
    }
}

#[cfg(any(feature = "syntax-syntect", feature = "syntax-lipan"))]
fn apply_document_syntax_theme(dv: &mut crate::widgets::DocumentView, theme: &Theme) {
    if let Some(strategy) = dv.code_syntax_strategy.as_mut() {
        apply_strategy_theme(strategy, theme);
    }
}

#[cfg(any(feature = "syntax-syntect", feature = "syntax-lipan"))]
fn apply_strategy_theme(
    strategy: &mut Rc<dyn crate::widgets::TextAreaColorStrategy>,
    theme: &Theme,
) {
    #[cfg(feature = "syntax-lipan")]
    if let Some(native) =
        (strategy.as_ref() as &dyn std::any::Any).downcast_ref::<crate::widgets::LipanSyntax>()
    {
        if native.inherits_theme() {
            *strategy = Rc::new(native.clone().palette(theme.syntax));
        }
        return;
    }
    #[cfg(feature = "syntax-syntect")]
    crate::widgets::apply_syntect_strategy_app_theme(strategy, theme);
}

/// Merge theme diff palette into a widget's diff palette using `Style::patch()`.
#[cfg(feature = "diff-view")]
fn apply_diff_palette_theme(palette: &mut crate::style::DiffPalette, theme: &Theme) {
    let t = &theme.diff;
    palette.context = t.context.patch(palette.context);
    palette.added = t.added.patch(palette.added);
    palette.removed = t.removed.patch(palette.removed);
    palette.empty = t.empty.patch(palette.empty);
    palette.added_word = t.added_word.patch(palette.added_word);
    palette.removed_word = t.removed_word.patch(palette.removed_word);
    palette.added_marker = t.added_marker.patch(palette.added_marker);
    palette.removed_marker = t.removed_marker.patch(palette.removed_marker);
    palette.context_line_number = t.context_line_number.patch(palette.context_line_number);
    palette.added_line_number = t.added_line_number.patch(palette.added_line_number);
    palette.removed_line_number = t.removed_line_number.patch(palette.removed_line_number);
    palette.context_separator_style = t
        .context_separator_style
        .patch(palette.context_separator_style);
}

#[cfg(feature = "diff-view")]
fn apply_diff_text_area_theme(text_area: &mut crate::widgets::TextArea, theme: &Theme) {
    let Some(strategy_rc) = text_area.color_strategy.as_mut() else {
        return;
    };

    // Clone+replace when the Rc is shared (e.g. Element was cloned into a
    // cache before theme application) so that Rc::get_mut succeeds.
    if Rc::get_mut(strategy_rc).is_none() {
        let Some(existing) = strategy_rc
            .as_ref()
            .as_any()
            .downcast_ref::<crate::widgets::DiffColorStrategy>()
        else {
            return;
        };
        *strategy_rc = Rc::new(existing.clone());
    }

    let Some(strategy) = Rc::get_mut(strategy_rc) else {
        return;
    };
    let Some(diff) = strategy
        .as_any_mut()
        .downcast_mut::<crate::widgets::DiffColorStrategy>()
    else {
        return;
    };

    apply_diff_palette_theme(&mut diff.style, theme);
    diff.selection_overlay = resolve_slot(theme, ThemeRole::Selection, &diff.selection_slot);
    #[cfg(any(feature = "syntax-syntect", feature = "syntax-lipan"))]
    if let Some(base) = diff.base.as_mut() {
        apply_strategy_theme(base, theme);
    }
    diff.recompute_strategy_cache_key();
    let themed_padding_gutter_style = diff.style.empty.patch(diff.style.context_line_number);
    if text_area.split_wrap_padding_gutter_style.is_some() {
        text_area.split_wrap_padding_gutter_style = Some(themed_padding_gutter_style);
    }
    if text_area.split_wrap_padding_style.is_some() {
        text_area.split_wrap_padding_style = Some(diff.style.empty);
    }
    if text_area.gutter_lines.is_some() {
        let gutter = crate::widgets::rebuild_diff_gutter_spans(diff.lines.as_ref(), diff.style);
        text_area.gutter_lines = Some(crate::widgets::apply_diff_gutter_selection(
            &gutter,
            diff.selected_lines.as_ref(),
            diff.selection_overlay,
        ));
    }
    if let Some(config) = text_area.diff_line_click.as_mut() {
        config.range_overlay = diff.selection_overlay;
    }
}

#[cfg(feature = "diff-view")]
fn apply_diff_document_theme(dv: &mut crate::widgets::DocumentView, theme: &Theme) {
    let Some(formatter_rc) = dv.formatter.as_mut() else {
        return;
    };

    // Try in-place mutation first; fall back to clone+replace when the Rc is
    // shared (e.g. Element was cloned into a cache before theme application).
    if Rc::get_mut(formatter_rc).is_none() {
        let Some(existing) = formatter_rc
            .as_ref()
            .as_any()
            .downcast_ref::<crate::widgets::DiffDocumentFormatter>()
        else {
            return;
        };
        *formatter_rc = Rc::from(crate::widgets::document_view::ContentFormatter::clone_box(
            existing,
        ));
    }

    let Some(formatter) = Rc::get_mut(formatter_rc) else {
        return;
    };
    let Some(diff) = formatter
        .as_any_mut()
        .downcast_mut::<crate::widgets::DiffDocumentFormatter>()
    else {
        return;
    };

    apply_diff_palette_theme(&mut diff.strategy_mut().style, theme);
    let selection_slot = diff.strategy().selection_slot;
    diff.strategy_mut().selection_overlay =
        resolve_slot(theme, ThemeRole::Selection, &selection_slot);
    #[cfg(any(feature = "syntax-syntect", feature = "syntax-lipan"))]
    if let Some(base) = diff.strategy_mut().base.as_mut() {
        apply_strategy_theme(base, theme);
    }
    diff.strategy_mut().recompute_strategy_cache_key();
    diff.refresh_formatter_cache_key();
    let themed_padding_gutter_style = diff
        .strategy()
        .style
        .empty
        .patch(diff.strategy().style.context_line_number);
    if dv.split_wrap_padding_gutter_style.is_some() {
        dv.split_wrap_padding_gutter_style = Some(themed_padding_gutter_style);
    }
    if dv.split_wrap_padding_style.is_some() {
        dv.split_wrap_padding_style = Some(diff.strategy().style.empty);
    }
    if dv.gutter_lines.is_some() {
        let gutter = crate::widgets::rebuild_diff_gutter_spans(
            diff.strategy().lines.as_ref(),
            diff.strategy().style,
        );
        dv.gutter_lines = Some(crate::widgets::apply_diff_gutter_selection(
            &gutter,
            diff.strategy().selected_lines.as_ref(),
            diff.strategy().selection_overlay,
        ));
    }
    if let Some(config) = dv.diff_line_click.as_mut() {
        config.range_overlay = diff.strategy().selection_overlay;
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use crate::core::element::{Element, ElementKind};
    use crate::test_backend::TestBackend;
    use crate::widgets::DocumentStyles;
    use crate::widgets::document_view::DocumentStyleSource;
    use crate::widgets::{DocumentView, ThemeProvider, VStack};
    use crate::{Mockup, Theme};

    fn collect_resolved(el: &Element, out: &mut Vec<Rc<DocumentStyles>>) {
        if let ElementKind::DocumentView(dv) = &el.kind {
            let DocumentStyleSource::Resolved(styles) = &dv.doc_styles else {
                panic!("expected resolved styles, got {:?}", dv.doc_styles);
            };
            out.push(Rc::clone(styles));
        }
        for child in el.kind.children() {
            collect_resolved(child, out);
        }
    }

    #[test]
    fn theme_provider_documents_share_styles_after_runtime_baking() {
        let mut backend = TestBackend::new(Mockup::new(|| {
            ThemeProvider::new(Theme::one_dark())
                .child(
                    VStack::new()
                        .child(DocumentView::new("a"))
                        .child(DocumentView::new("b")),
                )
                .into()
        }));
        backend.render();
        let mut styles = Vec::new();
        collect_resolved(backend.element(), &mut styles);
        assert_eq!(styles.len(), 2);
        assert!(Rc::ptr_eq(&styles[0], &styles[1]));
    }

    #[test]
    fn theme_document_styles_cache_reuses_rc_across_frames_and_updates_on_theme_change() {
        let theme_a = Theme::one_dark();
        let mut theme_b = Theme::one_dark();
        theme_b.document.code_block = crate::style::Style::new().bg(crate::style::Color::Blue);

        let baked_a1 =
            super::apply_document_theme_carve_out(&theme_a, DocumentView::new("a").into());
        let baked_a2 =
            super::apply_document_theme_carve_out(&theme_a, DocumentView::new("b").into());
        let baked_b =
            super::apply_document_theme_carve_out(&theme_b, DocumentView::new("c").into());

        let mut styles_a1 = Vec::new();
        let mut styles_a2 = Vec::new();
        let mut styles_b = Vec::new();
        collect_resolved(&baked_a1, &mut styles_a1);
        collect_resolved(&baked_a2, &mut styles_a2);
        collect_resolved(&baked_b, &mut styles_b);

        assert!(Rc::ptr_eq(&styles_a1[0], &styles_a2[0]));
        assert!(!Rc::ptr_eq(&styles_a1[0], &styles_b[0]));
        assert_eq!(
            styles_b[0].code_block_style.bg,
            Some(crate::style::Color::Blue.into())
        );
    }

    #[cfg(feature = "markdown")]
    #[test]
    fn shared_markdown_formatter_stays_shared_through_theme_baking() {
        let theme = Theme::one_dark();
        let baked_a = super::apply_document_theme_carve_out(
            &theme,
            DocumentView::new("# A").markdown().into(),
        );
        let baked_b = super::apply_document_theme_carve_out(
            &theme,
            DocumentView::new("# B").markdown().into(),
        );

        let ElementKind::DocumentView(dv_a) = &baked_a.kind else {
            panic!("expected DocumentView");
        };
        let ElementKind::DocumentView(dv_b) = &baked_b.kind else {
            panic!("expected DocumentView");
        };
        assert!(Rc::ptr_eq(
            dv_a.formatter.as_ref().expect("markdown formatter"),
            dv_b.formatter.as_ref().expect("markdown formatter"),
        ));
    }
}
