#[path = "suites/widget_behavior/animated_crossfade_render.rs"]
mod animated_crossfade_render;
#[path = "suites/widget_behavior/chart_axis_tick_labels.rs"]
mod chart_axis_tick_labels;
#[path = "suites/widget_behavior/choice_identity.rs"]
mod choice_identity;
#[path = "suites/widget_behavior/closing_modal_focus.rs"]
mod closing_modal_focus;
#[path = "suites/widget_behavior/compact_navigation.rs"]
mod compact_navigation;
#[path = "suites/widget_behavior/cursor_occlusion.rs"]
mod cursor_occlusion;
#[path = "suites/widget_behavior/custom_widget.rs"]
mod custom_widget;
#[path = "suites/widget_behavior/data_overflow_indicator_clicks.rs"]
mod data_overflow_indicator_clicks;
#[path = "suites/widget_behavior/data_semantics.rs"]
mod data_semantics;
#[path = "suites/widget_behavior/diagrams.rs"]
mod diagrams;
#[path = "suites/widget_behavior/disabled_focus.rs"]
mod disabled_focus;
#[path = "suites/widget_behavior/display_evidence.rs"]
mod display_evidence;
#[cfg(feature = "markdown")]
#[path = "suites/widget_behavior/document_tooltips.rs"]
mod document_tooltips;
#[path = "suites/widget_behavior/drag_drop_test_backend.rs"]
mod drag_drop_test_backend;
#[path = "suites/widget_behavior/drag_wrapper_clicks.rs"]
mod drag_wrapper_clicks;
#[path = "suites/widget_behavior/draggable_tab_bar_caps_render.rs"]
mod draggable_tab_bar_caps_render;
#[path = "suites/widget_behavior/draggable_tab_bar_clipped_render.rs"]
mod draggable_tab_bar_clipped_render;
#[path = "suites/widget_behavior/draggable_tab_bar_empty_text_render.rs"]
mod draggable_tab_bar_empty_text_render;
#[path = "suites/widget_behavior/draggable_tab_bar_empty_transfer.rs"]
mod draggable_tab_bar_empty_transfer;
#[path = "suites/widget_behavior/draggable_tab_bar_fixed_tabs.rs"]
mod draggable_tab_bar_fixed_tabs;
#[path = "suites/widget_behavior/draggable_tab_bar_hover_close_width.rs"]
mod draggable_tab_bar_hover_close_width;
#[path = "suites/widget_behavior/draggable_tab_bar_label_edge_fade.rs"]
mod draggable_tab_bar_label_edge_fade;
#[path = "suites/widget_behavior/editor_commands.rs"]
mod editor_commands;
#[path = "suites/widget_behavior/effect_scope_backdrop.rs"]
mod effect_scope_backdrop;
#[path = "suites/widget_behavior/file_tree_arrows.rs"]
mod file_tree_arrows;
#[path = "suites/widget_behavior/file_tree_collapsed_projection.rs"]
mod file_tree_collapsed_projection;
#[path = "suites/widget_behavior/file_tree_explorer_focus.rs"]
mod file_tree_explorer_focus;
#[path = "suites/widget_behavior/file_tree_show_root.rs"]
mod file_tree_show_root;
#[path = "suites/widget_behavior/file_tree_vim_jump.rs"]
mod file_tree_vim_jump;
#[path = "suites/widget_behavior/flow_in_hstack_wraps.rs"]
mod flow_in_hstack_wraps;
#[path = "suites/widget_behavior/flow_wrap_height_floor.rs"]
mod flow_wrap_height_floor;
#[path = "suites/widget_behavior/focus_groups.rs"]
mod focus_groups;
#[path = "suites/widget_behavior/focus_removed_widget_step.rs"]
mod focus_removed_widget_step;
#[path = "suites/widget_behavior/focus_request_restyles.rs"]
mod focus_request_restyles;
#[path = "suites/widget_behavior/frame_label_clicks.rs"]
mod frame_label_clicks;
#[path = "suites/widget_behavior/gantt_diagram_render.rs"]
mod gantt_diagram_render;
#[path = "suites/widget_behavior/host_drag_and_drop.rs"]
mod host_drag_and_drop;
#[path = "suites/widget_behavior/host_drag_out.rs"]
mod host_drag_out;
#[path = "suites/widget_behavior/in_process_hot_reload.rs"]
mod in_process_hot_reload;
#[path = "suites/widget_behavior/input_evidence.rs"]
mod input_evidence;
#[path = "suites/widget_behavior/input_submit.rs"]
mod input_submit;
#[cfg(not(target_arch = "wasm32"))]
#[path = "suites/widget_behavior/item_identity.rs"]
mod item_identity;
#[path = "suites/widget_behavior/item_visual_effects.rs"]
mod item_visual_effects;
#[path = "suites/widget_behavior/linked_scrollbar.rs"]
mod linked_scrollbar;
#[path = "suites/widget_behavior/list_click_events.rs"]
mod list_click_events;
#[path = "suites/widget_behavior/list_description_fit_render.rs"]
mod list_description_fit_render;
#[path = "suites/widget_behavior/list_description_spinner_render.rs"]
mod list_description_spinner_render;
#[path = "suites/widget_behavior/list_empty_text_padding_render.rs"]
mod list_empty_text_padding_render;
#[path = "suites/widget_behavior/list_row_hover.rs"]
mod list_row_hover;
#[path = "suites/widget_behavior/list_selection_highlight_lines.rs"]
mod list_selection_highlight_lines;
#[path = "suites/widget_behavior/modal_reserve_height.rs"]
mod modal_reserve_height;
#[path = "suites/widget_behavior/mouse_region_click_through.rs"]
mod mouse_region_click_through;
#[cfg(feature = "markdown")]
#[path = "suites/widget_behavior/mouse_region_document_measure.rs"]
mod mouse_region_document_measure;
#[path = "suites/widget_behavior/mouse_region_drag_threshold.rs"]
mod mouse_region_drag_threshold;
#[path = "suites/widget_behavior/mouse_region_local_click.rs"]
mod mouse_region_local_click;
#[path = "suites/widget_behavior/overlay_semantics.rs"]
mod overlay_semantics;
#[path = "suites/widget_behavior/progress_empty_track_surface.rs"]
mod progress_empty_track_surface;
#[path = "suites/widget_behavior/read_only_caret.rs"]
mod read_only_caret;
#[path = "suites/widget_behavior/resource.rs"]
mod resource;
#[path = "suites/widget_behavior/retained_scroll_popover.rs"]
mod retained_scroll_popover;
#[path = "suites/widget_behavior/roving_focus.rs"]
mod roving_focus;
#[path = "suites/widget_behavior/search_matching.rs"]
mod search_matching;
#[path = "suites/widget_behavior/search_palette_row_fit.rs"]
mod search_palette_row_fit;
#[path = "suites/widget_behavior/select_button_padding_render.rs"]
mod select_button_padding_render;
#[path = "suites/widget_behavior/select_keeps_focus.rs"]
mod select_keeps_focus;
#[path = "suites/widget_behavior/selection_api_consistency.rs"]
mod selection_api_consistency;
#[path = "suites/widget_behavior/semantic_layout.rs"]
mod semantic_layout;
#[path = "suites/widget_behavior/semantic_pointer.rs"]
mod semantic_pointer;
#[cfg(all(feature = "diff-view", feature = "ui-snapshot-json"))]
#[path = "suites/widget_behavior/semantic_snapshots.rs"]
mod semantic_snapshots;
#[path = "suites/widget_behavior/semantic_targets.rs"]
mod semantic_targets;
#[path = "suites/widget_behavior/sequence_diagram_theme_render.rs"]
mod sequence_diagram_theme_render;
#[path = "suites/widget_behavior/slider_key_step.rs"]
mod slider_key_step;
#[path = "suites/widget_behavior/splitter_drag_test_backend.rs"]
mod splitter_drag_test_backend;
#[path = "suites/widget_behavior/style_slot_render.rs"]
mod style_slot_render;
#[path = "suites/widget_behavior/table_default_columns_render.rs"]
mod table_default_columns_render;
#[path = "suites/widget_behavior/table_grid.rs"]
mod table_grid;
#[path = "suites/widget_behavior/table_pages.rs"]
mod table_pages;
#[path = "suites/widget_behavior/table_row_gap_render.rs"]
mod table_row_gap_render;
#[path = "suites/widget_behavior/table_styles_render.rs"]
mod table_styles_render;
#[path = "suites/widget_behavior/tabs_caps_render.rs"]
mod tabs_caps_render;
#[path = "suites/widget_behavior/text_edge_fade.rs"]
mod text_edge_fade;
#[path = "suites/widget_behavior/text_edit_actions.rs"]
mod text_edit_actions;
#[path = "suites/widget_behavior/tooltip_child_update.rs"]
mod tooltip_child_update;
#[path = "suites/widget_behavior/tooltip_delay.rs"]
mod tooltip_delay;
#[path = "suites/widget_behavior/tooltip_nested.rs"]
mod tooltip_nested;
#[path = "suites/widget_behavior/tooltip_swap_animation.rs"]
mod tooltip_swap_animation;
#[path = "suites/widget_behavior/tooltip_trigger_gestures.rs"]
mod tooltip_trigger_gestures;
#[path = "suites/widget_behavior/tooltip_warmup_groups.rs"]
mod tooltip_warmup_groups;
#[path = "suites/widget_behavior/uncontrolled_text_cursor.rs"]
mod uncontrolled_text_cursor;
#[path = "suites/widget_behavior/visual_updates.rs"]
mod visual_updates;

#[path = "suites/widget_behavior/modal_animation.rs"]
mod modal_animation;

#[path = "suites/widget_behavior/visibility_animation.rs"]
mod visibility_animation;

#[path = "suites/widget_behavior/toast_motion.rs"]
mod toast_motion;

#[path = "suites/widget_behavior/tree_item_columns.rs"]
mod tree_item_columns;

#[path = "suites/widget_behavior/tree_composed_rows.rs"]
mod tree_composed_rows;
#[path = "suites/widget_behavior/tree_ctrl_activation.rs"]
mod tree_ctrl_activation;

#[path = "suites/widget_behavior/toast_rich_message.rs"]
mod toast_rich_message;
#[path = "suites/widget_behavior/toast_width.rs"]
mod toast_width;
#[path = "suites/widget_behavior/tree_expansion_mode.rs"]
mod tree_expansion_mode;
#[path = "suites/widget_behavior/tree_file_tree_parity.rs"]
mod tree_file_tree_parity;
#[path = "suites/widget_behavior/tree_gap_before.rs"]
mod tree_gap_before;
#[path = "suites/widget_behavior/tree_pages_and_clicks.rs"]
mod tree_pages_and_clicks;
#[path = "suites/widget_behavior/tree_row_icons.rs"]
mod tree_row_icons;

#[path = "suites/widget_behavior/component_paste.rs"]
mod component_paste;
#[path = "suites/widget_behavior/context_menu_routing.rs"]
mod context_menu_routing;

#[path = "suites/widget_behavior/mouse_region_middle_click.rs"]
mod mouse_region_middle_click;

#[path = "suites/widget_behavior/command_palette_ranking.rs"]
mod command_palette_ranking;
#[path = "suites/widget_behavior/search_palette_items.rs"]
mod search_palette_items;

#[path = "suites/widget_behavior/form_controls.rs"]
mod form_controls;
#[path = "suites/widget_behavior/keyboard_access.rs"]
mod keyboard_access;
#[path = "suites/widget_behavior/responsive_layout.rs"]
mod responsive_layout;
#[path = "suites/widget_behavior/rich_content.rs"]
mod rich_content;
#[path = "suites/widget_behavior/segmented_control.rs"]
mod segmented_control;
#[path = "suites/widget_behavior/tab_selection.rs"]
mod tab_selection;
#[cfg(feature = "terminal")]
#[path = "suites/widget_behavior/terminal_corpus.rs"]
mod terminal_corpus;
#[cfg(feature = "terminal-images")]
#[path = "suites/widget_behavior/terminal_graphics_blockers.rs"]
mod terminal_graphics_blockers;
#[path = "suites/widget_behavior/watched_file.rs"]
mod watched_file;
#[path = "suites/widget_behavior/widget_first_chords.rs"]
mod widget_first_chords;
