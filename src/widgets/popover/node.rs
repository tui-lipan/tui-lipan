use crate::callback::Callback;
use crate::core::node::{NodeId, WidgetNode};
use crate::overlay::OverlayScope;
use crate::style::OverlayChrome;

/// Realized popover node.
#[derive(Clone)]
pub struct PopoverNode {
    pub trigger: Box<NodeId>,
    pub content: Box<NodeId>,
    /// Handler for popover close.
    pub on_close: Option<Callback<()>>,
    /// Whether popover is open.
    pub open: bool,
    pub(crate) animation: Option<crate::animation::VisibilityAnimationState>,
    pub(crate) chrome: Option<OverlayChrome>,
    /// Controlled value and availability, independent of the popup cursor.
    pub(crate) committed: Option<(std::sync::Arc<str>, bool)>,
    pub(crate) trigger_semantics: super::TriggerSemantics,
    /// Text of the content, when it describes the trigger.
    pub(crate) description: Option<std::sync::Arc<str>>,
    /// Whether content is rendered inline or via root overlay pipeline.
    pub scope: OverlayScope,
    /// Whether the root overlay captures and traps focus.
    pub capture_focus: bool,
    /// Whether unhandled pointer events are blocked by the popup rectangle.
    pub capture_pointer: bool,
    /// Whether the root overlay establishes focus automatically.
    pub auto_focus: bool,
    /// Whether `Esc` dismisses the root overlay directly or passes through to content.
    pub close_on_escape: bool,
    /// Whether clicking inside popup content preserves active text selections in underlying widgets.
    pub preserve_selection: bool,
    /// Exclusive bottom row (in content-local coordinates) needed to display
    /// this popover within an auto-height inline viewport.
    pub(crate) desired_bottom: u16,
}

impl WidgetNode for PopoverNode {}
