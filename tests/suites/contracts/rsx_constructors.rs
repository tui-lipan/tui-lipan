use std::collections::BTreeSet;

use tui_lipan::prelude::*;
use tui_lipan::style::StyleSlot;
use tui_lipan::{ContextMenuItem, Heatmap, HexArea, TestBackend, UiChildren};

macro_rules! constructor_examples {
    (
        $(
            $(#[$feature:meta])?
            $widget:ident { $key:ident: $value:expr $(, $($rest:tt)*)? }
            $(in $parent:ident $(via $prop:ident)?)?;
        )+
    ) => {
        const TESTED_CONSTRUCTORS: &[(&str, &str)] = &[
            $((stringify!($widget), stringify!($key))),+
        ];

        #[test]
        fn documented_constructor_nodes_compile_and_build() {
            $(
                $(#[$feature])?
                let _: Element = constructor_examples!(
                    @build [$widget { $key: $value $(, $($rest)*)? }] $(in $parent $(via $prop)?)?
                );
            )+
        }
    };
    (@build [$($node:tt)*] in $parent:ident via $prop:ident) => {
        rsx! { $parent { $prop: $($node)* } }
    };
    (@build [$($node:tt)*] in $parent:ident) => {
        rsx! { $parent { $($node)* } }
    };
    (@build [$($node:tt)*]) => {
        rsx! { $($node)* }
    };
}

// The same node syntax supplies the compile test and the coverage list.
constructor_examples! {
    AccordionItem { title: "Section", Text { content: "Body" } } in Accordion;
    AsciiCanvas { lines: ["..."] };
    Badge { content: "New" };
    Button { label: "OK" };
    Checkbox { checked: true };
    ContextMenu { trigger: Button::new("Menu") };
    ContextProvider { value: 42u32 };
    CustomWidget { draw: |canvas| canvas.cell(0, 0, '*', Style::new()) };
    Divider { orientation: Orientation::Horizontal };
    Scrollbar { target: "log" };
    DocumentView { value: "Document" };
    DraggableTab { label: "file.rs" } in DraggableTabBar;
    Field { label: "Name", Input { value: "" } } in Form;
    FileTree { root: "/home/user" };
    Flowchart { direction: FlowDirection::LeftRight };
    GraphNode { label: "Root", GraphNode { label: "Leaf" } } in Graph;
    Heatmap { data: [[0.0, 1.0]] };
    HexArea { bytes: vec![0u8, 1] };
    Hyperlink { label: "Docs", href: "https://example.com" };
    #[cfg(feature = "image")]
    Image { src: "logo.png" };
    Input { value: "Edited value" };
    ListItem { label: "Item 1" } in List;
    NumberInput { value: 12.5 };
    PaginationBar { state: PaginationState::new(12, 5) };
    ProgressBar { progress: 0.75 };
    #[cfg(feature = "qr-code")]
    QrCode { data: "hello", fit_within: (36, 18), fallback: Text::new("hello") };
    Radio { options: ["A", "B"] };
    SegmentedControl { options: ["A", "B"] };
    Slider { value: 0.5 };
    Sparkline { data: [1, 2, 3] };
    Splitter { orientation: Orientation::Vertical };
    Tab { label: "Tab 1" } in Tabs;
    Text { content: "Hello" };
    TextArea { value: "Edited value" };
    ThemeProvider { theme: Theme::default() };
    Toast { content: "Saved!" };
    Tooltip { content: "Help text" };
    Tree { root: TreeNode::new("Root") };
    TreeNode { item: "Root", key: "root", TreeNode { item: "Leaf" } } in Tree via root;
}

#[test]
fn constructor_compile_tests_cover_the_documented_keys() {
    let docs = include_str!("../../../docs/macros.md");
    let documented: BTreeSet<_> = docs
        .lines()
        .skip_while(|line| *line != "### Constructor Keys")
        .skip(1)
        .take_while(|line| !line.starts_with("### "))
        .filter_map(|line| {
            let mut cells = line.strip_prefix("| `")?.split("` | `");
            Some((cells.next()?, cells.next()?))
        })
        .collect();

    assert_eq!(documented, TESTED_CONSTRUCTORS.iter().copied().collect());
    assert_eq!(documented.len(), TESTED_CONSTRUCTORS.len());
}

#[test]
fn spinner_sequences_work_between_ordinary_setters_in_both_macros() {
    let rsx = rsx! {
        Spinner {
            label: "Saving",
            frames: [".", "界"],
            frame: 1,
        }
    };
    let ui = ui! { Spinner::new().label("Saving").frames([".", "界"]).frame(1) };
    for element in [rsx, ui] {
        let view = Mockup::new(move || element.clone());
        let backend = tui_lipan::TestBackend::new(view);
        let frame = backend.capture_frame();
        assert_eq!(frame.cells[0].symbol, "界");
        assert_eq!(frame.cells[3].symbol, "S");
        assert!(frame.plain_text().contains("Saving"));
    }
}

#[test]
fn grid_uses_its_uniform_columns_builder_in_rsx() {
    let _ = rsx! {
        Grid {
            uniform_columns: 3,
            Text { content: "First" },
        }
    };
}

#[test]
fn accordion_item_accepts_ui_children() {
    let _ = ui! {
        Accordion::new() => {
            AccordionItem::new("Section", Spacer::new()) => {
                Text::new("Body"),
            },
        }
    };
}

#[test]
fn a_custom_builder_can_implement_the_root_trait() {
    struct Panel(VStack);

    impl UiChildren<Text> for Panel {
        fn ui_child(self, child: Text) -> Self {
            Self(self.0.child(child))
        }
    }

    impl From<Panel> for Element {
        fn from(panel: Panel) -> Self {
            panel.0.into()
        }
    }

    let _ = ui! {
        Panel(VStack::new()) => {
            Text::new("Body"),
        }
    };
}

fn render_plain(element: Element, width: u16, height: u16) -> String {
    let view = Mockup::new(move || element.clone());
    let backend = TestBackend::new_with_viewport(
        view,
        Rect {
            x: 0,
            y: 0,
            w: width,
            h: height,
        },
    );
    backend.capture_frame().plain_text()
}

fn render_cells(element: Element, width: u16, height: u16) -> Vec<tui_lipan::CapturedCell> {
    let view = Mockup::new(move || element.clone());
    let backend = TestBackend::new_with_viewport(
        view,
        Rect {
            x: 0,
            y: 0,
            w: width,
            h: height,
        },
    );
    backend.capture_frame().cells
}

#[test]
fn animated_and_hyperlink_match_across_builder_ui_and_rsx() {
    let anim_builder: Element = Animated::new(Text::new("Fade")).opacity(1.0).into();
    let anim_ui = ui! {
        Animated::default().opacity(1.0) => {
            Text::new("Fade"),
        }
    };
    let anim_rsx = rsx! {
        Animated {
            opacity: 1.0,
            Text { content: "Fade" },
        }
    };

    let expected_anim = render_plain(anim_builder, 20, 3);
    assert!(expected_anim.contains("Fade"));
    assert_eq!(render_plain(anim_ui, 20, 3), expected_anim);
    assert_eq!(render_plain(anim_rsx, 20, 3), expected_anim);

    let link_builder: Element = Hyperlink::new("Docs").href("https://example.com").into();
    let link_ui = ui! { Hyperlink::new("Docs").href("https://example.com") };
    let link_rsx = rsx! {
        Hyperlink {
            label: "Docs",
            href: "https://example.com",
        }
    };

    let expected_link = render_cells(link_builder, 20, 3);
    assert_eq!(render_cells(link_ui, 20, 3), expected_link);
    assert_eq!(render_cells(link_rsx, 20, 3), expected_link);
}

#[test]
fn graph_node_and_tree_node_nest_and_key_identically_in_builder_ui_and_rsx() {
    let graph_builder: Element = Graph::new()
        .root(GraphNode::new("Root").child(GraphNode::new("Leaf")))
        .into();
    let graph_ui = ui! {
        Graph::new() => {
            GraphNode::new("Root") => {
                GraphNode::new("Leaf"),
            },
        }
    };
    let graph_rsx = rsx! {
        Graph {
            GraphNode {
                label: "Root",
                GraphNode { label: "Leaf" },
            },
        }
    };
    let expected_graph = render_plain(graph_builder, 30, 8);
    assert!(expected_graph.contains("Root"));
    assert!(expected_graph.contains("Leaf"));
    assert_eq!(render_plain(graph_ui, 30, 8), expected_graph);
    assert_eq!(render_plain(graph_rsx, 30, 8), expected_graph);

    let tree_builder: Element = Tree::new(
        TreeNode::new("src")
            .key("src-dir")
            .expanded(true)
            .child(TreeNode::new("main.rs").key("main-file")),
    )
    .into();
    let tree_ui = ui! {
        Tree::new(
            TreeNode::new("src")
                .key("src-dir")
                .expanded(true)
                .child(TreeNode::new("main.rs").key("main-file")),
        )
    };
    let tree_rsx = rsx! {
        Tree {
            root: TreeNode {
                item: "src",
                key: "src-dir",
                expanded: true,
                TreeNode {
                    item: "main.rs",
                    key: "main-file",
                },
            },
        }
    };
    let expected_tree = render_plain(tree_builder, 30, 6);
    assert!(expected_tree.contains("src"));
    assert!(expected_tree.contains("main.rs"));
    assert_eq!(render_plain(tree_ui, 30, 6), expected_tree);
    assert_eq!(render_plain(tree_rsx, 30, 6), expected_tree);

    // Leaf known nodes passed as property values (no child block) must still expand as rsx!
    // nodes rather than Rust struct literals, while real struct literals like Padding stay intact.
    let leaf_tree_builder: Element = Tree::new(TreeNode::new("Root").key("root")).into();
    let leaf_tree_rsx = rsx! {
        Tree {
            root: TreeNode {
                item: "Root",
                key: "root",
            },
        }
    };
    assert_eq!(
        render_plain(leaf_tree_rsx, 20, 4),
        render_plain(leaf_tree_builder, 20, 4)
    );

    let leaf_graph_builder: Element = Graph::new().root(GraphNode::new("Solo")).into();
    let leaf_graph_rsx = rsx! { Graph { root: GraphNode { label: "Solo" } } };
    assert_eq!(
        render_plain(leaf_graph_rsx, 20, 5),
        render_plain(leaf_graph_builder, 20, 5)
    );

    let struct_prop_builder: Element = Frame::new()
        .padding(Padding {
            top: 0,
            right: 1,
            bottom: 0,
            left: 1,
        })
        .child(Text::new("Padded"))
        .into();
    let struct_prop_rsx = rsx! {
        Frame {
            padding: Padding {
                top: 0,
                right: 1,
                bottom: 0,
                left: 1,
            },
            Text { content: "Padded" },
        }
    };
    assert_eq!(
        render_plain(struct_prop_rsx, 20, 3),
        render_plain(struct_prop_builder, 20, 3)
    );
}

#[test]
fn rsx_routes_widget_owned_constraints_to_builder_methods() {
    // Modal::max_height caps the dialog box rather than the outer portal placeholder.
    let make_tall_body =
        || VStack::new().children((0..10).map(|i| Element::from(Text::new(format!("Line {i}")))));
    let modal_builder: Element = Modal::new()
        .title("Cap")
        .height(Length::Auto)
        .max_height(Length::Px(5))
        .child(make_tall_body())
        .into();
    let modal_ui = ui! {
        Modal::new().title("Cap").height(Length::Auto).max_height(Length::Px(5)) => {
            make_tall_body(),
        }
    };
    let modal_rsx = rsx! {
        Modal {
            title: "Cap",
            height: Length::Auto,
            max_height: Length::Px(5),
            make_tall_body(),
        }
    };
    let expected_modal = render_plain(modal_builder, 40, 16);
    assert!(!expected_modal.contains("Line 8"));
    assert_eq!(render_plain(modal_ui, 40, 16), expected_modal);
    assert_eq!(render_plain(modal_rsx, 40, 16), expected_modal);

    // Popover::max_width caps the popup content rather than the trigger.
    let pop_builder: Element = Popover::new()
        .open(true)
        .trigger(Text::new("LongTriggerLabel"))
        .max_width(Length::Px(8))
        .content(Text::new("WidePopupContent"))
        .into();
    let pop_ui = ui! {
        Popover::new()
            .open(true)
            .trigger(Text::new("LongTriggerLabel"))
            .max_width(Length::Px(8)) => {
            Text::new("WidePopupContent"),
        }
    };
    let pop_rsx = rsx! {
        Popover {
            open: true,
            trigger: rsx! { Text { content: "LongTriggerLabel" } },
            max_width: Length::Px(8),
            Text { content: "WidePopupContent" },
        }
    };
    let expected_pop = render_plain(pop_builder, 40, 6);
    assert!(expected_pop.contains("LongTriggerLabel"));
    assert_eq!(render_plain(pop_ui, 40, 6), expected_pop);
    assert_eq!(render_plain(pop_rsx, 40, 6), expected_pop);

    // Toast::min_width / max_width participate in Toast::into_element() wrapping.
    let toast_builder: Element = Toast::new("A long toast notification message")
        .min_width(Length::Px(10))
        .max_width(Length::Px(16))
        .into();
    let toast_ui = ui! {
        Toast::new("A long toast notification message")
            .min_width(Length::Px(10))
            .max_width(Length::Px(16))
    };
    let toast_rsx = rsx! {
        Toast {
            content: "A long toast notification message",
            min_width: Length::Px(10),
            max_width: Length::Px(16),
        }
    };
    let expected_toast = render_plain(toast_builder, 40, 8);
    assert_eq!(render_plain(toast_ui, 40, 8), expected_toast);
    assert_eq!(render_plain(toast_rsx, 40, 8), expected_toast);

    // ContextMenu keeps rsx! min_width/max_width as Length Element constraints for backwards
    // compatibility (its u16 popup-width setters remain builder/ui!-only).
    let menu_builder: Element = Element::from(
        ContextMenu::new(Button::new("Menu"))
            .open(true)
            .entries([ContextMenuItem::new("open", "Open")]),
    )
    .min_width(Length::Px(14))
    .max_width(Length::Px(24));
    let menu_rsx = rsx! {
        ContextMenu {
            trigger: Button::new("Menu"),
            open: true,
            min_width: Length::Px(14),
            max_width: Length::Px(24),
            entries: [ContextMenuItem::new("open", "Open")],
        }
    };
    assert_eq!(
        render_plain(menu_rsx, 40, 8),
        render_plain(menu_builder, 40, 8)
    );

    // SearchPalette::max_width / max_height and Tooltip::max_width match across all three forms.
    let palette_builder: Element = SearchPalette::new()
        .max_width(Length::Px(24))
        .max_height(Length::Px(6))
        .items([SearchItem::new("Alpha", 1usize)])
        .into();
    let palette_ui = ui! {
        SearchPalette::new()
            .max_width(Length::Px(24))
            .max_height(Length::Px(6))
            .items([SearchItem::new("Alpha", 1usize)])
    };
    let palette_rsx = rsx! {
        SearchPalette {
            max_width: Length::Px(24),
            max_height: Length::Px(6),
            items: [SearchItem::new("Alpha", 1usize)],
        }
    };
    let expected_palette = render_plain(palette_builder, 40, 12);
    assert_eq!(render_plain(palette_ui, 40, 12), expected_palette);
    assert_eq!(render_plain(palette_rsx, 40, 12), expected_palette);

    let tip_builder: Element = Tooltip::new("Helpful description")
        .max_width(Length::Px(12))
        .child(Text::new("Hover"))
        .into();
    let tip_ui = ui! {
        Tooltip::new("Helpful description").max_width(Length::Px(12)) => {
            Text::new("Hover"),
        }
    };
    let tip_rsx = rsx! {
        Tooltip {
            content: "Helpful description",
            max_width: Length::Px(12),
            Text { content: "Hover" },
        }
    };
    let expected_tip = render_plain(tip_builder, 30, 4);
    assert_eq!(render_plain(tip_ui, 30, 4), expected_tip);
    assert_eq!(render_plain(tip_rsx, 30, 4), expected_tip);
}

#[test]
fn style_slot_quadruplets_match_across_builder_ui_and_rsx() {
    let accent = Style::new().fg(Color::Yellow).bold();

    let tabs_builder: Element = Tabs::new()
        .tab("One")
        .tab("Two")
        .selected(0)
        .active_style_slot(StyleSlot::Replace(accent))
        .focus_style_slot(StyleSlot::Inherit)
        .hover_style_slot(StyleSlot::Inherit)
        .tab_hover_style_slot(StyleSlot::Inherit)
        .into();
    let tabs_ui = ui! {
        Tabs::new()
            .selected(0)
            .active_style_slot(StyleSlot::Replace(accent))
            .focus_style_slot(StyleSlot::Inherit)
            .hover_style_slot(StyleSlot::Inherit)
            .tab_hover_style_slot(StyleSlot::Inherit) => {
            "One",
            "Two",
        }
    };
    let tabs_rsx = rsx! {
        Tabs {
            selected: 0,
            active_style_slot: StyleSlot::Replace(accent),
            focus_style_slot: StyleSlot::Inherit,
            hover_style_slot: StyleSlot::Inherit,
            tab_hover_style_slot: StyleSlot::Inherit,
            "One",
            "Two",
        }
    };
    let expected_tabs = render_cells(tabs_builder, 20, 3);
    assert_eq!(render_cells(tabs_ui, 20, 3), expected_tabs);
    assert_eq!(render_cells(tabs_rsx, 20, 3), expected_tabs);

    let dtabs_builder: Element = DraggableTabBar::new()
        .tab("a.rs")
        .selected(0)
        .active_style_slot(StyleSlot::Replace(accent))
        .focus_style_slot(StyleSlot::Inherit)
        .hover_style_slot(StyleSlot::Inherit)
        .tab_hover_style_slot(StyleSlot::Inherit)
        .into();
    let dtabs_rsx = rsx! {
        DraggableTabBar {
            selected: 0,
            active_style_slot: StyleSlot::Replace(accent),
            focus_style_slot: StyleSlot::Inherit,
            hover_style_slot: StyleSlot::Inherit,
            tab_hover_style_slot: StyleSlot::Inherit,
            DraggableTab { label: "a.rs" },
        }
    };
    assert_eq!(
        render_cells(dtabs_rsx, 20, 3),
        render_cells(dtabs_builder, 20, 3)
    );

    let log_builder: Element = LogView::new()
        .entries([LogEntry::info("needle hit")])
        .filter("needle")
        .match_style_slot(StyleSlot::Replace(accent))
        .into();
    let log_rsx = rsx! {
        LogView {
            entries: [LogEntry::info("needle hit")],
            filter: "needle",
            match_style_slot: StyleSlot::Replace(accent),
        }
    };
    assert_eq!(
        render_cells(log_rsx, 20, 3),
        render_cells(log_builder, 20, 3)
    );

    let modal_builder: Element = Modal::new()
        .title("Styled")
        .focus_style_slot(StyleSlot::Replace(accent))
        .child(Text::new("Body"))
        .into();
    let modal_rsx = rsx! {
        Modal {
            title: "Styled",
            focus_style_slot: StyleSlot::Replace(accent),
            Text { content: "Body" },
        }
    };
    assert_eq!(
        render_cells(modal_rsx, 30, 8),
        render_cells(modal_builder, 30, 8)
    );

    let region_builder: Element = MouseRegion::new()
        .hover_style_slot(StyleSlot::Replace(accent))
        .child(Text::new("Zone"))
        .into();
    let region_rsx = rsx! {
        MouseRegion {
            hover_style_slot: StyleSlot::Replace(accent),
            Text { content: "Zone" },
        }
    };
    assert_eq!(
        render_cells(region_rsx, 20, 3),
        render_cells(region_builder, 20, 3)
    );

    let menu_builder: Element = ContextMenu::new(Button::new("Act"))
        .open(true)
        .entries([ContextMenuItem::new("save", "Save").detail("Ctrl+S")])
        .active_detail_style(accent)
        .inherit_active_detail_style()
        .into();
    let menu_rsx = rsx! {
        ContextMenu {
            trigger: Button::new("Act"),
            open: true,
            entries: [ContextMenuItem::new("save", "Save").detail("Ctrl+S")],
            active_detail_style_slot: StyleSlot::Inherit,
        }
    };
    assert_eq!(
        render_cells(menu_rsx, 30, 6),
        render_cells(menu_builder, 30, 6)
    );

    let table_builder: Element = Table::new()
        .columns([TableColumn::new("name", "Name")])
        .rows([TableRow::new(["Alpha"])])
        .selected(0)
        .cursor_column("name")
        .cursor_style_slot(StyleSlot::Replace(accent))
        .hover_style_slot(StyleSlot::Inherit)
        .item_hover_style_slot(StyleSlot::Inherit)
        .selection_style_slot(StyleSlot::Replace(accent))
        .into();
    let table_ui = ui! {
        Table::new()
            .columns([TableColumn::new("name", "Name")])
            .rows([TableRow::new(["Alpha"])])
            .selected(0)
            .cursor_column("name")
            .cursor_style_slot(StyleSlot::Replace(accent))
            .hover_style_slot(StyleSlot::Inherit)
            .item_hover_style_slot(StyleSlot::Inherit)
            .selection_style_slot(StyleSlot::Replace(accent))
    };
    let table_rsx = rsx! {
        Table {
            columns: [TableColumn::new("name", "Name")],
            rows: [TableRow::new(["Alpha"])],
            selected: 0,
            cursor_column: "name",
            cursor_style_slot: StyleSlot::Replace(accent),
            hover_style_slot: StyleSlot::Inherit,
            item_hover_style_slot: StyleSlot::Inherit,
            selection_style_slot: StyleSlot::Replace(accent),
        }
    };
    let expected_table = render_cells(table_builder, 20, 4);
    assert_eq!(render_cells(table_ui, 20, 4), expected_table);
    assert_eq!(render_cells(table_rsx, 20, 4), expected_table);

    let text_area_builder: Element = TextArea::new("hello")
        .cursor(5)
        .anchor(Some(0))
        .show_selection_when_unfocused(true)
        .extend_unfocused_selection_style(accent)
        .into();
    let text_area_ui = ui! {
        TextArea::new("hello")
            .cursor(5)
            .anchor(Some(0))
            .show_selection_when_unfocused(true)
            .extend_unfocused_selection_style(accent)
    };
    let text_area_rsx = rsx! {
        TextArea {
            value: "hello",
            cursor: 5,
            anchor: Some(0),
            show_selection_when_unfocused: true,
            extend_unfocused_selection_style: accent,
        }
    };
    let expected_text_area = render_cells(text_area_builder, 20, 3);
    assert_eq!(render_cells(text_area_ui, 20, 3), expected_text_area);
    assert_eq!(render_cells(text_area_rsx, 20, 3), expected_text_area);
}
