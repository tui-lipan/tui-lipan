//! Mouse event dispatch logic.

mod click;
mod gather;
mod hover;
mod r#move;
mod scroll;
mod types;

pub(crate) use click::{
    click_count_at, process_input_click, process_textarea_click, process_textarea_sentinel_click,
};
#[cfg(feature = "diff-view")]
pub(crate) use gather::diff_line_event_at_node;
pub(crate) use gather::find_mouse_region_modifier_capture;
#[cfg(feature = "terminal")]
pub(crate) use gather::{ancestor_mouse_region_captures_mods, mods_contain};
pub(crate) use gather::{
    border_tab_at, find_ancestor_on_click, gather_draggable_tab_bar_action, gather_hit_actions,
    gather_text_area_change, resolve_left_click_target,
};
pub(crate) use hover::{
    clear_mouse_hover_state, dismiss_hover, document_hint_hover_state,
    emit_mouse_region_hover_changes, list_row_hover_state, mouse_region_accepts_point,
    mouse_region_hover_chains_differ, mouse_region_hover_state,
    mouse_region_hover_transition_affects_paint, release_pointer_hover, set_document_hint_hover,
    set_list_row_hover, should_hover,
};
pub(crate) use r#move::gather_mouse_move_action;
pub(crate) use scroll::{
    DiscreteScrollLeft, Wheel, WheelScroll, handle_scroll_wheel_n, scroll_wheel_n,
};
pub(crate) use types::*;
