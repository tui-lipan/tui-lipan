//! Widget definitions for tui-lipan.
//!
//! There are two types of widgets in tui-lipan: **primitives** and **composites**.
//!
//! # Primitive Widgets
//!
//! Primitives are the fundamental building blocks (like `Button`, `VStack`, `Text`).
//! They are implemented as directory modules containing:
//! - `mod.rs`: The public API (builder struct).
//! - `node.rs`: The internal render node (`WidgetNode` implementation).
//! - `layout.rs`: Layout logic (sizing and positioning).
//! - `reconcile.rs`: Diffing logic for updating the node.
//!
//! Example: `src/widgets/button/`
//!
//! # Composite Widgets
//!
//! Composites are higher-level widgets built by combining existing primitives.
//! They are typically implemented as single files that return a tree of other widgets.
//! They do not implement `WidgetNode` directly but instead return an `Element` (like a Component).
//!
//! Example: `src/widgets/badge.rs` (combines `Text` and `VStack` with specific styling).

mod accordion;
mod animated;
mod ascii_canvas;
mod badge;
#[cfg(feature = "big-text")]
mod big_text;
mod breadcrumb;
mod button;
mod canvas;
mod center;
mod center_pin;
mod chart;
mod checkbox;
mod choice;
mod class_diagram;
mod combo_box;
mod command_palette;
pub(crate) mod common;
pub(crate) mod containers;
mod context_menu;
mod context_provider;
mod custom;
mod date_picker;
#[cfg(feature = "diff-view")]
mod diff_view;
mod divider;
pub(crate) mod document_view;
mod drag_drop;
pub(crate) mod draggable_tab_bar;
mod effect_scope;
mod er_diagram;
mod file_tree;
mod flow;
mod flowchart;
mod form;
mod frame;
mod gantt_diagram;
mod graph;
mod grid;
mod heatmap;
mod hex_area;
pub(crate) mod hover_reveal;
mod hyperlink;
#[cfg(feature = "image")]
mod image;
mod input;
mod key_capture;
pub(crate) mod label;
pub(crate) mod list;
pub(crate) mod log_view;
#[cfg(feature = "terminal")]
mod managed_terminal;
mod marquee;
mod number_input;
pub use label::LabelPresentation;
pub use marquee::{Marquee, MarqueeDirection, MarqueeRepeat, MarqueeTrigger};
pub(crate) mod item_ids;
mod modal;
mod mouse_region;
mod multi_select;
mod pagination;
mod pan_view;
mod popover;
mod progress;
#[cfg(feature = "qr-code")]
mod qr_code;
mod radio;
pub(crate) mod scroll;
mod scroll_view;
mod scrollbar;
pub(crate) mod search_palette;
mod segment_cap;
mod segmented_control;
mod select;
mod selection;
mod sequence_diagram;
pub(crate) mod slider;
mod spacer;
mod sparkline;
mod spinner;
mod splitter;
mod state_diagram;
mod status_bar;
pub(crate) mod status_bar_layout;
pub(crate) mod table;
mod tabs;
#[cfg(feature = "terminal")]
mod terminal;
#[cfg(feature = "terminal")]
pub(crate) use terminal::presentation;
mod text;
mod text_area;
pub(crate) mod theme_provider;
mod time_picker;
pub(crate) mod toast;
mod tooltip;
mod tree;
mod zstack;

pub(crate) use scroll_view::node::{OffscreenDocSelection, SingleDocSelection};
pub(crate) use scroll_view::utils::{
    calc_scroll_view_window, normalize_input_offset, scroll_view_scrollbar_metrics,
};
pub(crate) use status_bar_layout::StatusBarLayout;
#[cfg(feature = "terminal-images")]
pub(crate) use terminal::{
    KITTY_PLACEHOLDER, composite_terminal_images, crop_for_visible_cells, image_cell_has_pixels,
    image_cell_is_opaque, image_covers_cell, kitty_diacritic, terminal_images_use_placements,
    unoccluded_terminal_images,
};
pub(crate) use text_area::TextAreaDispatch;
pub(crate) use text_area::TextAreaGeometry;
#[cfg(test)]
pub(crate) use text_area::text_area_dispatch;
pub(crate) use text_area::text_area_visual_line_for_cursor;
pub(crate) use text_area::{text_area_caret_col, text_area_cursor_reserve};

// Public re-exports.
pub use crate::utils::matcher::{CaseMatching, Normalization};
pub use accordion::{Accordion, AccordionExpansion, AccordionExpansionEvent, AccordionItem};
pub use animated::Animated;
pub use ascii_canvas::animation::{
    AnimationFrame, AsciiPlayback, FrameParseError, FrameSequence, FrameSequenceBuilder,
};
pub use ascii_canvas::{AsciiCanvas, AsciiCanvasBuffer, AsciiCell};
pub use badge::{Badge, BadgePosition};
#[cfg(feature = "big-text")]
pub use big_text::{BigFont, BigText, GlyphLayout, Shadow};
pub use breadcrumb::Breadcrumb;
pub use button::{Button, ButtonVariant};
pub use canvas::{Canvas, CanvasItem};
pub use center::Center;
pub use center_pin::CenterPin;
pub use chart::{Chart, ChartAxis, ChartSeries, ChartSeriesMode, ChartThreshold};
pub use checkbox::{Checkbox, CheckboxEvent, CheckboxState, CheckboxVariant};
pub use choice::{Choice, ChoiceEvent};
pub use class_diagram::{
    ClassDiagram, ClassDiagramTheme, ClassMember, ClassRelation, ClassRelationKind, ClassSpec,
    ClassVisibility,
};
pub use combo_box::{ComboBox, ComboBoxCommitEvent, ComboBoxCustomValue};
pub use command_palette::CommandPalette;
pub use containers::{FocusAccordion, FocusScope, FocusSizing, HStack, TabVariant, VStack};
pub use context_menu::{
    CheckPlacement, ContextMenu, ContextMenuEntry, ContextMenuItem, ContextMenuSubmenu,
};
pub use context_provider::ContextProvider;
pub use custom::{CustomCanvas, CustomWidget};
pub use date_picker::{
    CalendarLocale, DateEvent, DatePicker, DateRangeEvent, DateRangePicker, Weekday,
};
#[cfg(feature = "diff-view")]
pub(crate) use diff_view::{
    DiffColorStrategy, DiffContextSeparatorClickConfig, DiffDocumentFormatter, DiffLineClickConfig,
    SplitWrapDualPass, apply_diff_gutter_selection, element_subtree_has_split_wrap_sync,
    rebuild_diff_gutter_spans, split_wrap_layout_pass, split_wrap_pane_widths,
    split_wrap_scrollbar_cols_pair,
};
#[cfg(feature = "diff-view")]
pub use diff_view::{
    DiffContextExpansion, DiffContextRange, DiffContextSeparatorDirection,
    DiffContextSeparatorEvent, DiffData, DiffDataConfig, DiffDocument, DiffEdit, DiffHunkAnchor,
    DiffInlineBlock, DiffLineAnchor, DiffLineClickEvent, DiffLineRange, DiffLineRangeEvent,
    DiffLineSide, DiffPane, DiffPrefixes, DiffScrollEvent, DiffSourceLine, DiffView,
    DiffViewBackend, DiffViewMode, InvalidDiffRange,
};
pub use divider::{Divider, Orientation};
pub use document_view::diagram::{
    ClassMemberSpec as DiagramClassMemberSpec, ClassNodeSpec as DiagramClassNodeSpec,
    ClassRelationSpec as DiagramClassRelationSpec, ClassSpec as DiagramClassSpec,
    ClassVisibilitySpec as DiagramClassVisibilitySpec, DiagramDirection,
    ErAttributeSpec as DiagramErAttributeSpec, ErEntitySpec as DiagramErEntitySpec,
    ErRelationSpec as DiagramErRelationSpec, ErSpec as DiagramErSpec,
    FlowEdgeSpec as DiagramFlowEdgeSpec, FlowNodeShape as DiagramFlowNodeShape,
    FlowNodeSpec as DiagramFlowNodeSpec, FlowchartSpec as DiagramFlowchartSpec, ParsedDiagram,
    PieSliceSpec as DiagramPieSliceSpec, PieSpec as DiagramPieSpec,
    SequenceMessageSpec as DiagramSequenceMessageSpec,
    SequenceParticipantSpec as DiagramSequenceParticipantSpec, SequenceSpec as DiagramSequenceSpec,
    StateKindSpec as DiagramStateKindSpec, StateNodeSpec as DiagramStateNodeSpec,
    StateSpec as DiagramStateSpec, StateTransitionSpec as DiagramStateTransitionSpec,
};
pub use document_view::{
    CodeBlockHeader, CodeBlockPadding, ColumnAlign, ContentFormatter, DocumentClickEvent,
    DocumentImage, DocumentImageResolver, DocumentLineNumberMode, DocumentScrollMetrics,
    DocumentSelectEvent, DocumentStyles, DocumentTableWidthMode, DocumentView, FormatInput,
    FormattedBlock, FormattedDiagramBlock, FormattedDocument, FormattedLine, PlainFormatter,
    TableRowSeparators,
};
#[cfg(feature = "markdown")]
pub use document_view::{MarkdownFormatter, MarkdownSpacing, SourceSpacing};
pub use drag_drop::{
    DEFAULT_PREVIEW_MAX_HEIGHT, DEFAULT_PREVIEW_MAX_WIDTH, DragCancelEvent, DragLeaveEvent,
    DragOverEvent, DragPayload, DragPreview, DragPreviewAnchor, DragSlot, DragSlotAxis, DragSource,
    DragStartEvent, DragStartedEvent, DropEvent, DropHighlight, DropInsertion, DropSlot,
    DropTarget,
};
pub use draggable_tab_bar::{
    DragReorderMode, DraggableTab, DraggableTabActionEvent, DraggableTabBar,
    DraggableTabBarOverflow, DraggableTabBarVariant, DraggableTabCloseEvent,
    DraggableTabDragEndEvent, DraggableTabDragOutsideEvent, DraggableTabDragPayload,
    DraggableTabDragStartEvent, DraggableTabHitPart, DraggableTabKind, DraggableTabReorderEvent,
    DraggableTabReorderIdEvent, DraggableTabTransferEvent, DraggableTabTransferIdEvent,
};
pub use effect_scope::EffectScope;
pub use er_diagram::{ErAttribute, ErCardinality, ErDiagram, ErDiagramTheme, ErEntity, ErRelation};
pub use file_tree::{
    FileIconStyle, FileKind, FileTree, FileTreeChange, FileTreeChangeSource, FileTreeChangeStatus,
    FileTreeChangeView, FileTreeDirectoryListing, FileTreeEntry, FileTreeEntryRequest,
    FileTreeEntrySource, FileTreeEvent, FileTreeExplorerFocusOrigin, FileTreeGitStatusCache,
    FileTreeGitView, FileTreeItemStyle, FileTreeRefreshPolicy, FileTreeSuffixPriority,
    FileTreeToggleEvent, GitChangeState, GitFileStatus, GitIconStyle,
};
pub use flow::Flow;
pub use flowchart::{
    EdgeArrow, EdgeStyle, FlowDirection, Flowchart, FlowchartEdge, FlowchartEdgeEvent,
    FlowchartItemEvent, FlowchartItemPath, FlowchartNodeEvent, FlowchartNodeId,
    FlowchartSubgraphEvent, FlowchartTheme, NodeShape,
};
pub use form::{Field, Form, FormState, ValidationTicket};
pub use frame::{
    BorderLabels, BorderMergeMode, DecorationGlyph, DecorationPlacement, EdgeDecoration, Frame,
    FrameLabel, HeadingMode, TabEdge,
};
pub use gantt_diagram::{
    GanttDate, GanttDate as DiagramGanttDate, GanttDiagram, GanttDiagramTheme, GanttDuration,
    GanttDuration as DiagramGanttDuration, GanttError, GanttRenderRole, GanttSection,
    GanttSection as DiagramGanttSection, GanttSpec, GanttSpec as DiagramGanttSpec, GanttTask,
    GanttTask as DiagramGanttTask, GanttTaskStart, GanttTaskStart as DiagramGanttTaskStart,
    GanttTaskStatus, GanttTaskStatus as DiagramGanttTaskStatus,
};
pub use graph::{Graph, GraphDirection, GraphLayout, GraphNode, GraphNodeEvent, GraphNodePath};
pub use grid::{Grid, GridItem, GridProps};
pub use heatmap::{Heatmap, HeatmapCellMode, HeatmapLegendWidth};
pub use hex_area::{
    HexArea, HexAreaChangeEvent, HexAreaCursorEvent, HexAreaDeltaEvent, HexAreaEditEvent,
    HexAreaEditKind, HexBuffer,
};
pub use hyperlink::{Hyperlink, HyperlinkEvent};
#[cfg(feature = "image")]
pub use image::{Image, ImageFit, ImagePlayback, ImageProtocol, ImageRepeat, ImageSource};
pub use input::{Input, InputEvent};
pub use key_capture::KeyCapture;
pub use list::{
    List, ListConfig, ListEvent, ListHoverEvent, ListItem, ListItemGutter, ListItemLine,
    ListItemRole, ListItemStatus, ListRowView, ListSymbolPosition, ListTruncation,
};
pub use log_view::{
    LogBuffer, LogEntry, LogEntryId, LogFilterMode, LogLevel, LogView, LogViewEvent,
};
#[cfg(feature = "terminal")]
pub use managed_terminal::{
    ManagedTerminal, ManagedTerminalHandle, ManagedTerminalProps, ManagedTerminalStatus,
};
pub use modal::Modal;
pub use mouse_region::{DEFAULT_DRAG_THRESHOLD, MouseRegion};
pub use multi_select::{
    MultiSelect, MultiSelectChangeEvent, MultiSelectCommitEvent, MultiSelectDescriptionOverflow,
    MultiSelectDescriptionPlacement, MultiSelectItem, MultiSelectToggleEvent,
};
pub use number_input::{NumberInput, NumberInputAction, NumberInputEvent, NumberInputState};
pub use pagination::{
    PaginationAction, PaginationBar, PaginationButtonOverrides, PaginationInfo, PaginationLabels,
    PaginationState,
};
pub use pan_view::{PanEvent, PanKeymap, PanMetrics, PanView};
pub use popover::{Popover, PopoverOffset, PopoverPlacement};
pub use progress::{ProgressBar, ProgressEvent, ProgressStyle, ProgressTextPosition, ProgressZone};
#[cfg(feature = "qr-code")]
pub use qr_code::{QrCode, QrEcc, QrRender};
pub use radio::{Radio, RadioEvent, RadioLayout};
pub use scroll::ScrollAxis;
pub(crate) use scroll_view::node::{
    CachedChildWidth, HeightCacheItem, ScrollViewLayoutCache, VirtualChildEntry, VirtualHeightCache,
};
pub(crate) use scroll_view::reconcile::scroll_child_height_depends_on_width;
pub use scroll_view::{
    DragDropAutoscroll, ScrollBehavior, ScrollChildExitDirection, ScrollChildVisibility,
    ScrollClip, ScrollDistanceConfig, ScrollEvent, ScrollExitedChild, ScrollKeymap, ScrollMetrics,
    ScrollRequest, ScrollTarget, ScrollView, ScrollViewportEvent, ScrollVisibleChild,
    ScrollWheelBehavior, ScrollWheelConfig,
};
pub use scrollbar::Scrollbar;
pub use search_palette::{
    DescriptionOverflow, DescriptionPlacement, ItemDescription, SearchEntry, SearchEvent,
    SearchHighlight, SearchItem, SearchMatchMode, SearchPalette, rank_search_palette_indices,
    rank_search_palette_indices_with_mode, rank_search_palette_indices_with_score,
};
pub(crate) use segment_cap::caps_fit_padding;
pub use segment_cap::{CapSides, CapStyle};
pub use segmented_control::{SegmentedActivation, SegmentedControl, SegmentedEvent};
pub use select::{Select, SelectEvent};
pub use selection::TripleClickSelectionMode;
pub use sequence_diagram::{
    ActivationTheme, ActorKind, ActorRef, AutonumberTheme, FragmentGlyphs, FragmentKind,
    LifelineTheme, MessageGlyphs, MessageStyle, NotePlacement, SequenceDiagram,
    SequenceDiagramTheme, SequenceDiagramVariant, SequenceItemEvent, SequenceItemPath,
    SequenceMessage, SequenceStep,
};
pub use slider::Slider;
pub use spacer::Spacer;
pub use sparkline::{
    Sparkline, SparklineAggregation, SparklineBarsPreset, SparklineLineGlyphs, SparklineLinePreset,
    SparklineVariant, SparklineZeroPolicy,
};
pub use spinner::{Spinner, SpinnerFrames, SpinnerSpeed, SpinnerStyle};
pub use splitter::{Splitter, SplitterHandleMode, SplitterPaneLimits, SplitterResizeEvent};
pub use state_diagram::{
    StateDiagram, StateDiagramTheme, StateKind, StateNodeEvent, StateSpec, StateTransition,
};
pub use status_bar::{StatusBar, StatusBarItemSize};
pub use table::{
    ColumnWidth, Table, TableCell, TableCellEvent, TableColumn, TableDisclosureState, TableEvent,
    TableHeaderEvent, TablePageRequest, TablePages, TableResizeEvent, TableRow, TableRowEvent,
    TableRowRole, TableSort, TableSortDirection,
};
pub use tabs::{Tab, TabIdEvent, Tabs, TabsEvent, TabsOverflow};
pub(crate) use tabs::{tab_divider_width, tab_segment_width, tab_width_budgets};
#[cfg(all(feature = "terminal", unix))]
pub use terminal::TerminalPtyHandoff;
#[cfg(feature = "terminal")]
pub use terminal::{
    AltScreenHistoryReader, CopyModeAction, CopyModeGrid, CopyModeViewport, ForwardedMouseEvent,
    HistoryRead, HistoryReadError, HistoryReadFrame, HistoryReadRow, HistoryReadStep,
    KittyKeyboardFlags, ModifyOtherKeys, MouseEncoding, MouseMode, MouseModeState,
    MouseReportError, MouseReportGeometry, ProgramResumeEvent, ProgramStatusCause,
    ProgramStatusEvent, ProgramStatusRecord, ProgramStatusSnapshot, ProgramStatusState,
    ScrollbackLineage, SemanticMark, SemanticMarkKind, Terminal, TerminalBuffer, TerminalCellSize,
    TerminalClipboardEvent, TerminalClipboardTarget, TerminalColorPalette, TerminalCommandPhase,
    TerminalContextMenuPolicy, TerminalCopyMode, TerminalDecoration, TerminalHistorySnapshot,
    TerminalHyperlink, TerminalInputEvent, TerminalInputKind, TerminalKeyEncoder, TerminalKeyModes,
    TerminalLinkEvent, TerminalLinkKind, TerminalLinkPattern, TerminalLogicalLine,
    TerminalPasteEvent, TerminalPasteShortcutBehavior, TerminalPathFilter, TerminalPos,
    TerminalProgress, TerminalProgressState, TerminalPty, TerminalPtyConfig, TerminalPtyError,
    TerminalPtyEvent, TerminalReadGate, TerminalReadGateStats, TerminalRenderSnapshot,
    TerminalScreen, TerminalScreenHandle, TerminalSelection, TerminalSelectionEvent,
    TerminalSemanticEvent, TerminalSemanticState, TerminalTextPosition, TerminalUnderline,
    TerminalViewport, TerminalWorkingDirectory, TerminalWorkingDirectorySource, absolute_line,
    encode_mouse_event, encode_paste, focus_sequences, from_viewport, key_event_to_bytes,
    mouse_event_to_bytes, paste_sequences, rebase_selection, terminal_selection_text, to_viewport,
    viewport_row,
};
#[cfg(feature = "terminal-images")]
pub use terminal::{
    GraphicsMediaPolicy, GraphicsRelayPolicy, ImagePlacementIdentity, ImagePlacementKey,
    ImageSourceKey, ImageSourceRevision, TerminalImage, TerminalImageCrop, TerminalImagePlacement,
    TerminalMediaWork, TerminalPreparedInput,
};
pub use text::{Overflow, Text, TextSource};
pub use text_area::{
    IMAGE_SENTINEL_BASE, SENTINEL_BASE, SentinelEvent, SentinelId, TextArea,
    TextAreaClipboardTransform, TextAreaClipboardTransformEvent, TextAreaColorInput,
    TextAreaColorLines, TextAreaColorStrategy, TextAreaCursorMetrics, TextAreaDecoration,
    TextAreaDecorationKind, TextAreaEvent, TextAreaGutter, TextAreaGutterColumn,
    TextAreaGutterSign, TextAreaImageMode, TextAreaLineNumberMode, TextAreaMetrics,
    TextAreaPasteEvent, TextAreaPreset, TextAreaSentinel, TextAreaSentinelClickEvent,
    TextAreaSentinelClickKind, TextAreaSnapshot, TextAreaStateChangeEvent,
    TextAreaStateChangeReason, TextAreaVimConfig, TextAreaVimCurrentLineHighlight,
    TextAreaVimKeyBinding, TextAreaVimKeymap, TextAreaVimMode, TextAreaVirtualText,
    VirtualTextPlacement, insert_sentinel,
};
pub(crate) use text_area::{
    TEXT_AREA_LAYER_PRIORITY_CURRENT_SEARCH, TEXT_AREA_LAYER_PRIORITY_SEARCH,
    TEXT_AREA_LAYER_PRIORITY_SELECTION, TextAreaColorCache, TextAreaLayerKind, TextAreaRangeLayer,
    TextAreaStyledSegment, TextAreaVimSearchFeedback, TextAreaVisualCache, TextAreaVisualKeyArgs,
    TextAreaVisualLine, VirtualTextLayoutCtx, eol_virtual_texts_for_visual_line,
    hash_peer_source_lines, inline_virtual_insertions_for_line,
    inline_virtual_texts_for_visual_line, layout_line_with_inline_virtual_text,
    make_text_area_visual_key, public_decoration_layers_for_visible_range, resolve_text_area_spans,
    segments_from_plain, segments_from_spans, sentinel_info_for, text_area_total_gutter_width,
    text_area_virtual_text_hash,
};
pub use theme_provider::ThemeProvider;
pub use time_picker::{TimeOfDay, TimePicker};

#[cfg(feature = "syntax-lipan")]
pub use text_area::LipanSyntax;
#[cfg(feature = "syntax-syntect")]
pub use text_area::{
    SyntectDocumentFormatter, SyntectStrategy, apply_syntect_strategy_app_theme, language_from_path,
};
pub use toast::{Toast, ToastCopyAffordance};
pub use tooltip::{DEFAULT_TOOLTIP_SKIP_DELAY, Tooltip, TooltipConfig, TooltipContent};
pub use tree::{
    IndentStyle, Tree, TreeBranch, TreeEvent, TreeExpansionMode, TreeGuides, TreeHoverEvent,
    TreeKeymap, TreeNode, TreePath, TreeToggleEvent,
};
pub use zstack::ZStack;

pub(crate) mod internal;

#[cfg(feature = "terminal")]
pub use terminal::{
    DamagedRow, GraphicsDamage, PresentedTerminal, TerminalDamage, TerminalMutation,
    TerminalPresentationSubscription,
};

#[cfg(feature = "terminal-images")]
pub use terminal::{
    GraphicsDependency, TerminalImmutableFile, TerminalOutputClass, TerminalOutputMedia,
    TerminalOutputTransaction,
};

pub use crate::core::terminal_metrics::{TerminalGraphicsMetrics, terminal_graphics_metrics};
