//! Native control geometry reuses the actual layout and hit regions. The terminal paint
//! supplies the final palette, including focus, hover, disabled and selection overrides.
//! A primitive masks only the glyphs it supersedes. In particular we never read an
//! editor's unmasked value or cover its text, caret, IME or selected ranges.

use unicode_width::UnicodeWidthStr;

use super::native_geometry::{chrome_rect, scroll_content};
use crate::core::node::{Node, NodeId, NodeKind, NodeTree, ScrollbarAxis, WidgetNode};
use crate::host::{
    CellGrid, CellRef, NativeAlign, NativeFont, NativePrimitive, NativeRect, NativeSpan,
    PresentationFrame,
};
use crate::style::{Align, Color, Edge, Rect, Theme};
use crate::widgets::internal::{ButtonNode, CheckboxNode, ProgressNode, SliderNode};
use crate::widgets::{
    ButtonVariant, CheckboxState, CheckboxVariant, DecorationGlyph, DecorationPlacement,
    ProgressStyle, ProgressTextPosition,
};

pub(crate) fn collect(
    tree: &NodeTree,
    focused: Option<NodeId>,
    hovered: Option<NodeId>,
    frame: &PresentationFrame<'_>,
    output: &mut [Vec<NativePrimitive>],
) {
    for node in tree.iter() {
        if node.portal_suppressed
            || !matches!(
                node.kind,
                NodeKind::Button(_)
                    | NodeKind::Checkbox(_)
                    | NodeKind::Input(_)
                    | NodeKind::Slider(_)
                    | NodeKind::ProgressBar(_)
                    | NodeKind::TextArea(_)
                    | NodeKind::Frame(_)
                    | NodeKind::List(_)
                    | NodeKind::ScrollView(_)
                    | NodeKind::Table(_)
                    | NodeKind::DocumentView(_)
                    | NodeKind::Scrollbar(_)
            )
        {
            continue;
        }
        let scrolling_list = matches!(node.kind, NodeKind::List(_))
            .then(|| scroll_content(node.id, frame))
            .flatten();
        if let Some((index, buffer)) = scrolling_list {
            Control::new(node, focused, frame, output, (index, buffer, buffer)).captions(buffer);
        }
        let Some(bounds) = chrome_rect(tree, node.id, frame) else {
            continue;
        };
        let mut paint = Control::new(node, focused, frame, output, bounds);
        match &node.kind {
            NodeKind::Button(button) => {
                paint.button(button, focused == Some(node.id), hovered == Some(node.id))
            }
            NodeKind::Checkbox(check) => paint.checkbox(check),
            NodeKind::Slider(slider) => paint.slider(slider, node.rect),
            NodeKind::ProgressBar(progress) => paint.progress(progress, node.rect),
            NodeKind::Input(input) => {
                if input.reserve_error_row || input.error.is_some() {
                    paint.rect.height -= paint.ch;
                }
                paint.editor(input.border, input.disabled, input.error.is_some());
            }
            NodeKind::TextArea(input) => paint.editor(input.border, input.disabled, false),
            NodeKind::Frame(panel)
                if !panel.border && panel.style.bg.is_some() && !panel.decorations.is_empty() =>
            {
                let left = panel.decorations.iter().any(|d| {
                    d.edge == Edge::Left
                        && d.placement == DecorationPlacement::Border
                        && d.glyph == DecorationGlyph::AutoBlock
                });
                let foot = panel.decorations.iter().any(|d| {
                    d.edge == Edge::Bottom
                        && d.placement == DecorationPlacement::Outside
                        && d.glyph == DecorationGlyph::HalfBlock
                });
                if left {
                    paint.panel(foot);
                }
            }
            NodeKind::List(list) if scrolling_list.is_none() => {
                let inner = node.rect.inner(list.border, list.padding);
                paint.captions(paint.translated(node.rect, inner));
            }
            _ => {}
        }
        if matches!(
            node.kind,
            NodeKind::List(_)
                | NodeKind::ScrollView(_)
                | NodeKind::Table(_)
                | NodeKind::TextArea(_)
                | NodeKind::DocumentView(_)
                | NodeKind::Scrollbar(_)
        ) {
            paint.scrollbars(tree, node);
        }
    }
}

struct Control<'a, 'b> {
    rect: NativeRect,
    clip: NativeRect,
    theme: &'a Theme,
    grid: CellGrid<'a>,
    cw: f32,
    ch: f32,
    focused: bool,
    output: &'b mut Vec<NativePrimitive>,
}

fn concrete(color: Color, fallback: Color) -> Color {
    if color.to_rgb().is_some() {
        color
    } else {
        fallback
    }
}

fn colors(cell: CellRef<'_>) -> (Color, Color) {
    let mods = cell.modifiers();
    let (fg, bg) = if mods.reverse {
        (cell.bg(), cell.fg())
    } else {
        (cell.fg(), cell.bg())
    };
    let fg = if mods.dim && fg != Color::Reset {
        fg.dim_by(0.35)
    } else {
        fg
    };
    (fg, bg)
}

fn center(rect: NativeRect, width: f32, height: f32) -> NativeRect {
    NativeRect::new(
        rect.x + (rect.width - width) * 0.5,
        rect.y + (rect.height - height) * 0.5,
        width,
        height,
    )
}

impl<'a, 'b> Control<'a, 'b> {
    fn new(
        node: &'a Node,
        focused: Option<NodeId>,
        frame: &PresentationFrame<'a>,
        output: &'b mut [Vec<NativePrimitive>],
        (index, rect, clip): (usize, NativeRect, NativeRect),
    ) -> Self {
        let theme = node.active_theme();
        Self {
            rect,
            clip,
            theme,
            grid: frame.surfaces[index].cells,
            focused: focused == Some(node.id) && theme.focus_decoration,
            cw: frame.cell_size.width.max(1) as f32,
            ch: frame.cell_size.height.max(1) as f32,
            output: &mut output[index],
        }
    }

    fn at(&self, x: f32, y: f32) -> Option<CellRef<'a>> {
        if x < 0.0 || y < 0.0 {
            return None;
        }
        self.grid
            .cell((x / self.cw).floor() as u16, (y / self.ch).floor() as u16)
            .filter(|cell| !cell.is_transparent() && !cell.modifiers().hidden)
    }

    fn translated(&self, outer: Rect, inner: Rect) -> NativeRect {
        NativeRect::new(
            self.rect.x + (f32::from(inner.x) - f32::from(outer.x)) * self.cw,
            self.rect.y + (f32::from(inner.y) - f32::from(outer.y)) * self.ch,
            f32::from(inner.w) * self.cw,
            f32::from(inner.h) * self.ch,
        )
    }

    fn accent(&self) -> Color {
        self.theme.accent.resolved_fg().unwrap_or(Color::Reset)
    }

    fn ink(&self, rect: NativeRect) -> Option<Color> {
        self.at(rect.x + rect.width * 0.5, rect.y + rect.height * 0.5)
            .map(|c| c.fg())
    }

    fn paint(
        &mut self,
        rect: NativeRect,
        fill: Color,
        stroke: Option<(Color, f32)>,
        radius: f32,
        replace: Option<NativeRect>,
    ) {
        let visible = self.clip.intersection(rect);
        if visible.width <= 0.0 || visible.height <= 0.0 {
            return;
        }
        self.output.push(NativePrimitive::Box {
            rect,
            clip: self.clip,
            fill,
            stroke,
            radius: radius.min(rect.width.min(rect.height) * 0.5),
            replace,
        });
    }

    fn pill(&mut self, rect: NativeRect, color: Color, replace: Option<NativeRect>) {
        self.paint(rect, color, None, rect.height * 0.5, replace);
    }

    fn label(
        &mut self,
        rect: NativeRect,
        text: String,
        align: NativeAlign,
        cell: CellRef<'a>,
        spans: Vec<NativeSpan>,
    ) {
        let flags = cell.modifiers();
        if text.is_empty()
            || text.len() > 16384
            || text.chars().any(char::is_control)
            || flags.hidden
            || rect.width <= 0.0
        {
            return;
        }
        self.output.push(NativePrimitive::Text {
            backdrop: None,
            rect,
            clip: self.clip,
            text,
            color: colors(cell).0,
            font: NativeFont::Sans,
            size: (self.ch * 0.73).max(1.0),
            bold: flags.bold,
            italic: flags.italic,
            align,
            replace: Some(rect),
            spans,
        });
    }

    fn button(&mut self, button: &ButtonNode, focused: bool, hovered: bool) {
        let rect = self.rect;
        if rect.width < self.cw * 2.0 || rect.height < self.ch {
            return;
        }
        let y = rect.y + ((rect.height / self.ch - 1.0) * 0.5).floor() * self.ch;
        let mut text = String::new();
        let mut sample = None;
        let mut spans = Vec::new();
        let mut x = rect.x;
        let outlined = button.variant == ButtonVariant::Outlined
            && rect.height >= self.ch * 3.0
            && rect.width >= self.cw * 3.0;
        while x < rect.x + rect.width {
            let Some(cell) = self.at(x, y) else { return };
            let first = x == rect.x;
            let edge = first || x + self.cw >= rect.x + rect.width;
            x += self.cw;
            let symbol = cell.symbol();
            // A later ZStack sibling can cover a control on the same surface.
            // Promote only glyphs that still belong to this button.
            if edge
                && button.variant == ButtonVariant::Bracket
                && symbol != if first { "[" } else { "]" }
            {
                return;
            }
            if cell.is_continuation() || (sample.is_none() && symbol.trim().is_empty()) {
                continue;
            }
            if edge
                && (button.variant == ButtonVariant::Bracket
                    || outlined
                    || (button.variant == ButtonVariant::Filled
                        && button
                            .cap
                            .chars()
                            .is_some_and(|(l, r)| symbol.starts_with(if first { l } else { r }))))
            {
                continue;
            }
            if !matches!(symbol, " " | "…")
                && !button.label.contains(symbol)
                && !button.icon.as_ref().is_some_and(|s| s.contains(symbol))
                && !button.shortcut.as_ref().is_some_and(|s| s.contains(symbol))
            {
                return;
            }
            sample.get_or_insert((cell, x - self.cw));
            let flags = cell.modifiers();
            let span = NativeSpan {
                start: text.len() as u32,
                color: colors(cell).0,
                background: None,
                bold: flags.bold,
                italic: flags.italic,
                font: NativeFont::Sans,
            };
            if !symbol.trim().is_empty()
                && spans.last().is_none_or(|last| {
                    NativeSpan {
                        start: span.start,
                        ..*last
                    } != span
                })
            {
                spans.push(span);
            }
            text.push_str(symbol);
        }
        let Some((cell, label_x)) = sample else {
            return;
        };
        let text = text.trim_end();
        if spans.len() > 256
            || text.len() > 16384
            || text.is_empty()
            || text.chars().any(char::is_control)
        {
            return;
        }
        // The painted cells include the parent's background. A foreground-only
        // action (such as a modal close hint) owns no fill or corners to clear.
        // Leave the inherited paint intact and shape just its visible label.
        if button.variant == ButtonVariant::Filled
            && !crate::render::renderers::button::paints_fill(button, self.theme, focused, hovered)
        {
            if self.focused && !button.disabled {
                self.paint(
                    rect,
                    Color::Transparent,
                    Some((self.accent(), 1.5)),
                    self.ch * 0.35,
                    None,
                );
            }
            let width = text.width() as f32 * self.cw;
            self.label(
                NativeRect::new(label_x, y, width, self.ch),
                text.to_owned(),
                NativeAlign::Center,
                cell,
                spans,
            );
            return;
        }
        let (fg, bg) = colors(cell);
        let fg = concrete(fg, self.accent());
        let color = if self.focused && !button.disabled {
            self.accent()
        } else {
            fg
        };
        let fill = match button.variant {
            ButtonVariant::Outlined => Color::Transparent,
            ButtonVariant::Filled => concrete(bg, self.theme.surface.element),
            ButtonVariant::Bracket => {
                concrete(bg, self.theme.surface.panel).blend_toward(color, 0.1)
            }
        };
        let stroke = if self.focused || button.variant != ButtonVariant::Filled {
            Some((
                if self.focused || outlined {
                    color
                } else {
                    color.blend_toward(fill, 0.63)
                },
                if self.focused { 1.5 } else { 1.0 },
            ))
        } else {
            None
        };
        let body = rect.inset(self.cw * 0.10, self.ch * 0.055);
        let radius = self.ch * 0.35;
        // The fallback still fills square corners, even when its glyphs are
        // suppressed. Clear only a button's own fill, using the adjacent backdrop.
        if button.variant == ButtonVariant::Filled && bg.to_rgb().is_some() {
            let behind = [
                (rect.x - self.cw, y),
                (rect.x + rect.width, y),
                (rect.x, rect.y - self.ch),
                (rect.x, rect.y + rect.height),
            ]
            .into_iter()
            .filter_map(|(x, y)| self.at(x, y))
            .map(|c| colors(c).1)
            .find(|color| *color != bg && color.to_rgb().is_some())
            .unwrap_or(self.theme.surface.backdrop);
            self.paint(rect, behind, None, 0.0, None);
        }
        self.paint(body, fill, stroke, radius, Some(rect));
        let align = match button.align {
            Align::Start => NativeAlign::Left,
            Align::End => NativeAlign::Right,
            _ => NativeAlign::Center,
        };
        self.label(
            body.inset(self.cw * 0.50, 0.0),
            text.to_owned(),
            align,
            cell,
            spans,
        );
    }

    fn checkbox(&mut self, check: &CheckboxNode) {
        if matches!(check.variant, CheckboxVariant::Custom { .. }) {
            return;
        }
        let rect = NativeRect::new(
            self.rect.x + self.cw * f32::from(check.padding.left),
            self.rect.y + self.ch * f32::from(check.padding.top),
            self.cw * f32::from(check.variant.width()),
            self.ch,
        );
        if rect.x + rect.width > self.rect.x + self.rect.width {
            return;
        }
        let Some(cell) = self.at(rect.x, rect.y) else {
            return;
        };
        let marker = match check.state {
            CheckboxState::Checked => check.variant.checked_str(),
            CheckboxState::Unchecked => check.variant.unchecked_str(),
            CheckboxState::Indeterminate => check.variant.indeterminate_str(),
        };
        if !marker.chars().enumerate().all(|(i, expected)| {
            self.at(rect.x + i as f32 * self.cw, rect.y)
                .is_some_and(|c| c.symbol().starts_with(expected))
        }) {
            return;
        }
        let (fg, bg) = colors(cell);
        let bg = concrete(bg, self.theme.surface.backdrop);
        let fg = concrete(fg, self.accent());
        let active = check.state != CheckboxState::Unchecked;
        let mark = if active { bg } else { fg };
        let fill = if active {
            fg
        } else {
            bg.blend_toward(fg, 0.12)
        };
        let switch = check.variant == CheckboxVariant::Switch;
        // A switch's terminal glyph occupies one cell. Use some of the
        // label gap so the knob has room for two distinct positions.
        let mut slot = rect;
        if switch && check.gap > 0 && rect.x + rect.width + self.cw <= self.rect.x + self.rect.width
        {
            slot.width += self.cw * 0.75;
        }
        let size = (self.ch * if switch { 0.95 } else { 0.69 }).min(slot.width * 0.92);
        let shape = if switch {
            center(slot, size, size * 0.58)
        } else {
            center(rect, size, size)
        };
        let round = switch || check.variant == CheckboxVariant::Circle;
        self.paint(
            shape,
            fill,
            Some((fg, if self.focused { 1.75 } else { 1.0 })),
            if round { size } else { size * 0.23 },
            Some(rect),
        );
        if switch {
            let mut knob = center(shape, shape.height * 0.7, shape.height * 0.7);
            knob.x += match check.state {
                CheckboxState::Checked => size * 0.20,
                CheckboxState::Unchecked => -size * 0.20,
                CheckboxState::Indeterminate => 0.0,
            };
            self.pill(knob, mark, None);
        } else if active {
            if check.state == CheckboxState::Indeterminate {
                self.pill(center(shape, size * 0.6, size * 0.15), mark, None);
            } else if round {
                self.pill(center(shape, size * 0.46, size * 0.46), mark, None);
            } else {
                self.output.push(NativePrimitive::Text {
                    backdrop: None,
                    rect: shape,
                    clip: self.clip,
                    text: "✓".into(),
                    color: mark,
                    font: NativeFont::Sans,
                    size: (size * 0.88).max(1.0),
                    bold: true,
                    italic: false,
                    align: NativeAlign::Center,
                    replace: None,
                    spans: Vec::new(),
                });
            }
        }
        if check.label.is_some() {
            let x = rect.x + rect.width + self.cw * f32::from(check.gap);
            let end = self.rect.x + self.rect.width - self.cw * f32::from(check.padding.right);
            if end > x {
                self.captions(NativeRect::new(x, rect.y, end - x, self.ch));
            }
        }
    }

    fn slider(&mut self, slider: &SliderNode, outer: Rect) {
        let Some(g) = crate::app::input::geometry::slider_track_geometry(slider, outer) else {
            return;
        };
        let track = self.translated(
            outer,
            Rect {
                x: g.track_x,
                y: g.track_y,
                w: g.track_w,
                h: 1,
            },
        );
        let fraction = if slider.max > slider.min {
            ((slider.value - slider.min) / (slider.max - slider.min)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        if !fraction.is_finite() || slider.filled_track_gradient.is_some() {
            return;
        }
        let length = track.width - self.cw;
        let x = track.x + self.cw * 0.5;
        let y = track.y + self.ch * 0.5;
        let pos = (fraction * f64::from(g.track_w - 1)).round() as u16;
        let fraction = fraction as f32;
        let Some(thumb) = self.at(x + f32::from(pos) * self.cw, y) else {
            return;
        };
        if thumb.symbol() != slider.thumb_symbol
            && slider.hover_thumb_symbol.as_deref() != Some(thumb.symbol())
        {
            return;
        }
        for i in 0..g.track_w {
            if i == pos {
                continue;
            }
            let expected = if i < pos {
                &slider.filled_track_symbol
            } else {
                &slider.track_symbol
            };
            if !self
                .at(x + f32::from(i) * self.cw, y)
                .is_some_and(|c| c.symbol() == expected.as_str())
            {
                return;
            }
        }
        let bg = concrete(thumb.bg(), self.theme.surface.backdrop);
        let fg = concrete(thumb.fg(), self.accent());
        let filled = self.at(x, y).map_or(fg, |c| concrete(c.fg(), fg));
        let height = (self.ch * 0.17).max(1.0);
        let line = NativeRect::new(x, y - height * 0.5, length, height);
        self.pill(line, bg.blend_toward(fg, 0.28), Some(track));
        self.pill(
            NativeRect {
                width: length * fraction,
                ..line
            },
            filled,
            None,
        );
        let d = self.cw.min(self.ch * 0.65);
        let knob = NativeRect::new(x + length * fraction - d * 0.5, y - d * 0.5, d, d);
        self.paint(
            knob,
            fg,
            Some((if self.focused { self.accent() } else { bg }, 1.0)),
            d,
            (length <= 0.0).then_some(track),
        );
    }

    fn progress(&mut self, progress: &ProgressNode, outer: Rect) {
        // Preserve custom per-cell markers, embedded text, zones and gradients.
        if !matches!(
            progress.progress_style,
            ProgressStyle::Block | ProgressStyle::Line
        ) || progress.target.is_some()
            || !progress.zones.is_empty()
            || progress.filled_gradient.is_some()
            || !progress.progress.is_finite()
        {
            return;
        }
        let inner = outer.inset(progress.padding);
        let mut track = self.translated(outer, inner);
        let mut above = false;
        for (text, position) in [
            (
                progress.label.as_deref().map(UnicodeWidthStr::width),
                progress.label_position,
            ),
            (
                progress
                    .show_percentage
                    .then(|| progress.format.percentage(progress.progress).len()),
                progress.percentage_position,
            ),
        ] {
            let Some(width) = text else { continue };
            let width = (width + 1) as f32 * self.cw;
            match position.resolved(progress.progress_style, inner.h) {
                ProgressTextPosition::Middle => return,
                ProgressTextPosition::Left => {
                    track.x += width;
                    track.width -= width;
                }
                ProgressTextPosition::Right => track.width -= width,
                ProgressTextPosition::Above => above = true,
                ProgressTextPosition::Below => {}
            }
        }
        if track.width <= 0.0 || inner.h == 0 {
            return;
        }
        if above {
            track.y += self.ch;
        }
        track.height = self.ch;
        let Some(sample) = self.at(
            if progress.inverted {
                track.x + track.width - self.cw
            } else {
                track.x
            },
            track.y,
        ) else {
            return;
        };
        let block = progress.progress_style == ProgressStyle::Block;
        for i in 0..(track.width / self.cw) as u16 {
            if !self
                .at(track.x + f32::from(i) * self.cw, track.y)
                .is_some_and(|c| {
                    if block {
                        c.symbol() == " "
                    } else {
                        matches!(c.symbol(), "━" | "─")
                    }
                })
            {
                return;
            }
        }
        let fg = concrete(if block { sample.bg() } else { sample.fg() }, self.accent());
        let bg = progress
            .style
            .resolved_bg()
            .unwrap_or(self.theme.surface.backdrop);
        if block {
            self.paint(track, bg, None, 0.0, None);
        }
        let line = center(
            track,
            track.width,
            self.ch * if block { 0.38 } else { 0.18 },
        );
        self.pill(line, bg.blend_toward(fg, 0.24), Some(track));
        let width = (progress.progress.clamp(0.0, 1.0) as f32) * line.width;
        let x = if progress.inverted {
            line.x + line.width - width
        } else {
            line.x
        };
        self.pill(NativeRect { x, width, ..line }, fg, None);
    }

    fn editor(&mut self, bordered: bool, disabled: bool, error: bool) {
        let rect = self.rect;
        if rect.width < self.cw * 3.0 || rect.height < self.ch {
            return;
        }
        let line = if error {
            self.theme.status.error
        } else if self.focused {
            self.accent()
        } else {
            self.theme.border.resolved_fg().unwrap_or(self.accent())
        };
        let Some(sample) = self.at(rect.x, rect.y) else {
            return;
        };
        if bordered && rect.height >= 3.0 * self.ch {
            if !sample.symbol().starts_with(|ch| matches!(ch, '─'..='╿')) {
                return;
            }
            // Suppress only the original border. Preserve anything painted inside it,
            // including the editor's gutter, annotations, preedit and placeholders.
            let color = concrete(sample.fg(), line);
            for edge in [
                NativeRect {
                    height: self.ch,
                    ..rect
                },
                NativeRect {
                    y: rect.y + rect.height - self.ch,
                    height: self.ch,
                    ..rect
                },
                NativeRect {
                    width: self.cw,
                    ..rect
                },
                NativeRect {
                    x: rect.x + rect.width - self.cw,
                    width: self.cw,
                    ..rect
                },
            ] {
                self.paint(edge, Color::Transparent, None, 0.0, Some(edge));
            }
            self.paint(
                rect.inset(self.cw * 0.23, self.ch * 0.2),
                Color::Transparent,
                Some((color, if self.focused { 1.6 } else { 1.0 })),
                self.ch * 0.38,
                None,
            );
        } else if (self.focused || error) && !disabled {
            // An unbordered editor often sits on the same baseline as other controls.
            // Keep the focus cue below its text, inside the existing hit target.
            let bg = concrete(sample.bg(), self.theme.surface.element);
            let line = if error {
                line
            } else {
                bg.blend_toward(line, 0.58)
            };
            let h = (self.ch * 0.065).max(1.0);
            self.pill(
                NativeRect::new(rect.x, rect.y + rect.height - h, rect.width, h),
                line,
                None,
            );
        }
    }

    fn panel(&mut self, foot: bool) {
        let r = self.rect;
        if r.width < self.cw * 4.0
            || r.height < self.ch * 2.0
            || (r.width >= self.cw * f32::from(self.grid.width())
                && r.height >= self.ch * f32::from(self.grid.height()))
        {
            return;
        }
        let Some(rule) = self.at(r.x, r.y) else {
            return;
        };
        if !matches!(rule.symbol(), "┃" | "│" | "╻" | "╽" | "╿") {
            return;
        }
        let h = r.height - if foot { self.ch * 0.5 } else { 0.0 };
        let body = NativeRect {
            x: r.x + self.cw,
            width: r.width - self.cw,
            height: h,
            ..r
        };
        let background = concrete(rule.bg(), self.theme.surface.backdrop);
        let Some(sample) = self.at(body.x, body.y) else {
            return;
        };
        let fill = sample.bg();
        if fill.to_rgb().is_none() {
            return;
        }
        if foot {
            let band = NativeRect {
                x: body.x,
                y: r.y + r.height - self.ch,
                width: body.width,
                height: self.ch,
            };
            if self
                .at(band.x + band.width * 0.5, band.y)
                .is_some_and(|c| c.symbol() == "▀")
            {
                self.paint(band, background, None, 0.0, Some(band));
                self.paint(
                    NativeRect {
                        height: self.ch * 0.5,
                        ..band
                    },
                    fill,
                    None,
                    0.0,
                    None,
                );
            }
        }
        // Cut the corners only in blank padding. Drawing a filled panel would
        // obscure child elements that still use their original terminal glyphs.
        let radius = (self.ch * 0.45).min(self.cw * 0.95);
        let clip = self.clip;
        for x in [body.x, body.x + body.width - radius] {
            for y in [body.y, body.y + body.height - radius] {
                let corner = NativeRect::new(x, y, radius, radius);
                if self
                    .at(x, y)
                    .is_some_and(|c| c.symbol() == " " || (foot && c.symbol() == "▀"))
                {
                    self.clip = clip.intersection(corner);
                    self.paint(corner, background, None, 0.0, None);
                    self.paint(body, fill, None, radius, None);
                }
            }
        }
        self.clip = clip;
        let edge = NativeRect {
            width: self.cw,
            ..r
        };
        let stripe = center(
            NativeRect { height: h, ..edge },
            self.cw * 0.30,
            h - self.ch * 0.30,
        );
        self.pill(stripe, rule.fg(), Some(edge));
    }

    fn captions(&mut self, rect: NativeRect) {
        let visible = rect.intersection(self.clip);
        if visible.width < self.cw || visible.height < self.ch {
            return;
        }
        let first = visible.x.max(0.0).ceil();
        let end = (visible.x + visible.width).min(self.cw * f32::from(self.grid.width()));
        let mut y = visible.y.max(0.0);
        let bottom = (visible.y + visible.height).min(self.ch * f32::from(self.grid.height()));
        while y + self.ch <= bottom {
            // Keep individual caption columns independent so shortcuts remain aligned.
            let mut x = first;
            while x + self.cw <= end {
                let left = x;
                x += self.cw;
                let Some(cell) = self.at(left, y) else {
                    continue;
                };
                let flags = cell.modifiers();
                if cell.is_continuation()
                    || cell.symbol() == " "
                    || flags.reverse
                    || flags.dim
                    || flags.underline.is_some()
                    || flags.strikethrough
                    || cell.hyperlink().is_some()
                {
                    continue;
                }
                let mut text = cell.symbol().to_owned();
                let mut space = false;
                let mut right = x;
                while x + self.cw <= end {
                    let Some(next) = self.at(x, y) else { break };
                    if !next.is_continuation()
                        && (cell.fg() != next.fg()
                            || cell.bg() != next.bg()
                            || flags != next.modifiers()
                            || next.hyperlink().is_some())
                    {
                        break;
                    }
                    if next.symbol() == " " {
                        if space {
                            break;
                        }
                        space = true;
                    } else {
                        if space {
                            text.push(' ');
                        }
                        space = false;
                        text.push_str(next.symbol());
                        right = x + self.cw;
                    }
                    x += self.cw;
                }
                // Do not turn marker glyphs, box borders or colour swatches into text.
                if !text.chars().any(char::is_alphanumeric)
                    || text.chars().any(|c| matches!(c, '─'..='▟'))
                {
                    continue;
                }
                let tail = end - right <= self.cw * 2.0 && left > first + visible.width * 0.5;
                self.label(
                    NativeRect::new(left, y, right - left, self.ch),
                    text,
                    if tail {
                        NativeAlign::Right
                    } else {
                        NativeAlign::Left
                    },
                    cell,
                    Vec::new(),
                );
            }
            y += self.ch;
        }
    }

    fn scrollbars(&mut self, tree: &NodeTree, node: &Node) {
        let vertical = tree.ancestor_frame_integrated_vscrollbar_x(node.parent);
        let horizontal = tree.ancestor_frame_integrated_hscrollbar_y(node.parent);
        for zone in node
            .kind
            .scrollbar_zones(node.id, node.rect, vertical, horizontal)
        {
            let metrics = if matches!(node.kind, NodeKind::Scrollbar(_)) {
                tree.linked_scrollbar(node.id).map(|(_, m)| m)
            } else {
                crate::app::input::scrollbar::compute_metrics(node, zone.axis).map(|m| m.core)
            };
            let Some(metrics) = metrics.filter(|m| m.max_offset > 0 && m.thumb_len > 0) else {
                continue;
            };
            let track = self.translated(node.rect, zone.rect);
            let vertical = zone.axis == ScrollbarAxis::Vertical;
            let unit = if vertical { track.height } else { track.width }
                / (metrics.max_thumb_start + metrics.thumb_len) as f32;
            let thickness = self.cw.min(self.ch) * 0.43;
            let length = metrics.thumb_len as f32 * unit;
            let start = metrics.thumb_start as f32 * unit;
            let bar = if vertical {
                center(track, thickness, track.height)
            } else {
                center(track, track.width, thickness)
            };
            let thumb = if vertical {
                NativeRect {
                    y: bar.y + start,
                    height: length,
                    ..bar
                }
            } else {
                NativeRect {
                    x: bar.x + start,
                    width: length,
                    ..bar
                }
            };
            let Some(color) = self.ink(thumb) else {
                continue;
            };
            let rail = self.theme.surface.backdrop.blend_toward(color, 0.12);
            self.pill(bar, rail, Some(track));
            self.pill(thumb, color, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::component::{Component, Context, Update};
    use crate::host::{HostProfile, HostedApp, PixelSize};
    use crate::widgets::{Input, Slider, Text, VStack, ZStack};
    use crate::{App, TestBackend};

    struct Settings;

    impl Component for Settings {
        type Properties = ();
        type State = ();
        type Message = ();
        fn create_state(&self, _: &()) {}
        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
            Update::none()
        }
        fn view(&self, _: &Context<Self>) -> crate::core::element::Element {
            VStack::new()
                .child(Slider::new(25.0).label("音").show_value(false))
                .child(Input::new("secret").mask(Some('*')))
                .child(
                    ZStack::new()
                        .child(Slider::new(50.0))
                        .child(Text::new("Paused")),
                )
                .into()
        }
    }

    #[test]
    fn native_track_preserves_wide_caption_and_editor_keeps_its_masked_cells() {
        let area = Rect {
            x: 0,
            y: 0,
            w: 19,
            h: 5,
        };
        let mut layout = TestBackend::new_with_viewport(Settings, area);
        layout.render();
        let profile = HostProfile::new(
            area.w,
            area.h,
            PixelSize {
                width: 10,
                height: 20,
            },
        );
        let mut host = HostedApp::new(App::new(), Settings, (), profile, ()).unwrap();
        let frame = host.frame().unwrap().unwrap();
        let grid = frame.surfaces[0].cells;
        assert_eq!(grid.cell(0, 0).unwrap().symbol(), "音");
        assert_eq!(grid.cell(0, 4).unwrap().symbol(), "P");
        let masked = (0..area.w)
            .filter(|&x| grid.cell(x, 2).unwrap().symbol() == "*")
            .count();
        assert_eq!(masked, 6);
        let mut output = vec![Vec::new(); frame.surfaces.len()];
        collect(&layout.runner.core.tree, None, None, &frame, &mut output);
        let mut masks = Vec::new();
        for primitive in &output[0] {
            match primitive {
                NativePrimitive::Box {
                    replace: Some(r), ..
                } => masks.push(*r),
                NativePrimitive::Text { text, .. } => assert!(!text.contains("secret")),
                _ => {}
            }
        }
        assert!(
            masks.iter().all(|r| r.y < 80.0),
            "the covered slider must not replace the status"
        );
        // The label takes two cells, then a gap. The thumb moves continuously
        // between the centres of the first and last track cells.
        assert!(masks.contains(&NativeRect::new(30.0, 0.0, 160.0, 20.0)));
        assert!(
            output[0]
                .iter()
                .any(|op| matches!(op, NativePrimitive::Box {
            rect, stroke:Some(_), ..
        } if rect.y < 20.0 && (rect.x + rect.width * 0.5 - 72.5).abs() < 0.01))
        );
        let editor = NativeRect::new(10.0, 40.0, 170.0, 20.0);
        assert!(masks.iter().any(|r| r.y >= 20.0));
        assert!(masks.iter().all(|r| {
            let overlap = editor.intersection(*r);
            overlap.width * overlap.height == 0.0
        }));
    }

    #[test]
    fn inline_button_keeps_its_modal_background_and_label_width() {
        use crate::style::Style;
        use crate::widgets::{Button, HStack};

        const PANEL: Color = Color::Rgb(20, 20, 20);
        const ACTION: Color = Color::Rgb(50, 80, 150);
        struct Header;
        impl Component for Header {
            type Properties = ();
            type State = ();
            type Message = ();
            fn create_state(&self, _: &()) {}
            fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
                Update::none()
            }
            fn view(&self, _: &Context<Self>) -> crate::core::element::Element {
                HStack::new()
                    .style(Style::new().bg(PANEL))
                    .child(
                        Button::filled("esc")
                            .style(Style::new().fg(Color::Gray))
                            .padding(0)
                            .focusable(false),
                    )
                    .child(Text::new("   "))
                    .child(
                        Button::filled("OK")
                            .style(Style::new().fg(Color::Gray))
                            .focus_style(Style::new().bg(ACTION)),
                    )
                    .into()
            }
        }

        let area = Rect {
            x: 0,
            y: 0,
            w: 14,
            h: 1,
        };
        let app = || App::new().focus_policy(crate::FocusPolicy::Auto);
        let mut layout = TestBackend::new_with_app_and_viewport(app(), Header, (), area);
        layout.render();
        let profile = HostProfile::new(
            area.w,
            area.h,
            PixelSize {
                width: 10,
                height: 20,
            },
        );
        let mut host = HostedApp::new(app(), Header, (), profile, ()).unwrap();
        let frame = host.frame().unwrap().unwrap();
        let first = frame.surfaces[0].cells.cell(0, 0).unwrap();
        assert_eq!((first.symbol(), first.bg()), ("e", PANEL));
        let mut output = vec![Vec::new(); frame.surfaces.len()];
        collect(
            &layout.runner.core.tree,
            layout.focused(),
            None,
            &frame,
            &mut output,
        );
        let ops = &output[0];
        assert!(
            !ops.iter()
                .any(|op| matches!(op, NativePrimitive::Box {rect, ..} if rect.x < 30.0)),
            "a foreground-only button must not repaint the modal"
        );
        assert!(ops.iter().any(|op| matches!(op, NativePrimitive::Text {text, rect, ..} if text == "esc" && rect.width == 30.0)));
        assert!(ops.iter().any(
            |op| matches!(op, NativePrimitive::Box {fill: ACTION, radius, ..} if *radius > 0.0)
        ));
    }

    #[test]
    fn list_scroll_keeps_thumb_stationary_and_shapes_the_peeking_row() {
        use crate::automation::ClockMode;
        use crate::host::{HostEvent, HostScroll, PresentOutcome, ScrollDelta, Wait};
        use crate::widgets::{List, ListItem};

        struct Menu;
        impl Component for Menu {
            type Properties = ();
            type State = ();
            type Message = ();
            fn create_state(&self, _: &()) {}
            fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
                Update::none()
            }
            fn view(&self, _: &Context<Self>) -> crate::core::element::Element {
                List::new()
                    .scrollbar(true)
                    .items((0..40).map(|i| ListItem::new(format!("Entry {i}"))))
                    .into()
            }
        }

        let area = Rect {
            x: 0,
            y: 0,
            w: 30,
            h: 8,
        };
        let mut layout = TestBackend::new_with_viewport(Menu, area);
        layout.render();
        let mut profile = HostProfile::new(
            area.w,
            area.h,
            PixelSize {
                width: 10,
                height: 20,
            },
        );
        profile.clock = ClockMode::Controlled;
        profile.max_surfaces = 4;
        let mut host = HostedApp::new(App::new(), Menu, (), profile, ()).unwrap();
        assert_eq!(host.advance().unwrap(), Wait::Now);
        let generation = host.frame().unwrap().unwrap().generation;
        host.presented(generation, PresentOutcome::Presented);
        host.dispatch(HostEvent::Scroll(HostScroll::new(
            ScrollDelta::Pixels { x: 0.0, y: -6.0 },
            5,
            3,
        )));
        assert_eq!(host.advance().unwrap(), Wait::Now);
        let frame = host.frame().unwrap().unwrap();
        assert_eq!(frame.surfaces.len(), 2);
        let mut output = vec![Vec::new(); frame.surfaces.len()];
        collect(&layout.runner.core.tree, None, None, &frame, &mut output);
        assert!(output[0].iter().any(|op| matches!(op, NativePrimitive::Box { replace: Some(r), .. } if r.width == 10.0 && r.height == 160.0)));
        assert!(output[1].iter().any(|op| matches!(op, NativePrimitive::Text { text, rect, clip, .. } if text.contains("Entry 8") && rect.y == 160.0 && clip.height == 180.0)));
    }
}
