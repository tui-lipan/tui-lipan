use std::cell::RefCell;
use std::rc::Rc;

use crate::callback::Callback;
use crate::core::node::{NodeId, NodeKind, NodeTree, WidgetNode};
use crate::layout::reconcile::resolve_rect_with_auto;
use crate::style::{LayoutConstraints, Length, Rect, Style, Theme};

use super::{CustomArea, CustomWidget};

/// Local writes in draw order, before contrast, compositing and parent effects.
#[derive(Clone)]
pub(crate) struct Drawing {
    pub area: CustomArea,
    pub theme: Rc<Theme>,
    // A single backing string keeps cell-by-cell drawing from allocating per glyph.
    pub text: String,
    pub writes: Vec<(u16, u16, std::ops::Range<usize>, Style)>,
}

#[derive(Clone)]
pub(crate) struct CustomWidgetNode {
    pub widget: CustomWidget,
    pub drawing: RefCell<Option<Drawing>>,
}

impl WidgetNode for CustomWidgetNode {
    fn is_disabled(&self) -> bool {
        self.widget.disabled
    }
    fn is_focusable(&self) -> bool {
        self.widget
            .focusable
            .unwrap_or(self.widget.on_key.is_some())
    }
    fn is_tab_stop(&self) -> bool {
        self.is_focusable() && self.widget.tab_stop
    }
    fn on_focus_callback(&self) -> Option<&Callback<()>> {
        self.widget.on_focus.as_ref()
    }
    fn on_blur_callback(&self) -> Option<&Callback<()>> {
        self.widget.on_blur.as_ref()
    }
    fn has_on_click(&self) -> bool {
        !self.widget.disabled
            && (self.widget.on_click.is_some()
                || self.widget.on_mouse_down.is_some()
                || self.widget.on_mouse_up.is_some())
    }
    fn has_on_mouse_move(&self) -> bool {
        !self.widget.disabled && self.widget.on_mouse_move.is_some()
    }
    fn is_hoverable(&self) -> bool {
        !self.widget.disabled
            && (self.is_focusable() || self.has_on_click() || self.has_on_mouse_move())
    }
    fn interactive_pointer_shape_at(&self, _: i16, _: i16, _: Rect) -> Option<crate::PointerShape> {
        self.has_on_click().then_some(crate::PointerShape::Pointer)
    }
}

pub(crate) fn reconcile_custom_widget(
    tree: &mut NodeTree,
    id: NodeId,
    widget: &CustomWidget,
    rect: Rect,
    constraints: &LayoutConstraints,
) -> NodeId {
    let node = tree.node_mut(id);
    let measured = if widget.width == Length::Auto || widget.height == Length::Auto {
        widget.intrinsic(
            Some(constraints.clamp_width(rect.w, rect.w).min(rect.w)),
            Some(constraints.clamp_height(rect.h, rect.h).min(rect.h)),
        )
    } else {
        (rect.w, rect.h)
    };
    node.rect = resolve_rect_with_auto(
        rect,
        constraints,
        widget.width,
        widget.height,
        measured.0,
        measured.1,
    );
    node.children.clear();
    if let NodeKind::CustomWidget(previous) = &mut node.kind {
        if widget.revision.is_none() || previous.widget.revision != widget.revision {
            *previous.drawing.get_mut() = None;
        }
        previous.widget = widget.clone();
    } else {
        node.kind = NodeKind::CustomWidget(Box::new(CustomWidgetNode {
            widget: widget.clone(),
            drawing: RefCell::default(),
        }));
    }
    id
}
