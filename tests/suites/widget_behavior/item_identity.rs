//! Semantic IDs follow the item a row, tab or cell shows, so a screen reader notices another
//! active item and an action never lands on whatever took its place.
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use tui_lipan::host::{
    HostEvent, HostProfile, HostSemanticAction, HostSemanticActionKind, HostedApp, PixelSize,
    PresentOutcome, Wait,
};
use tui_lipan::prelude::*;
use tui_lipan::{
    ComboBox, FileTreeChangeSource, FileTreeDirectoryListing, SearchItem, SearchMatchMode,
    SearchPalette, SemanticNode, SemanticNodeId, SemanticRole, SemanticTree,
};

type Report = Callback<String>;
type View = fn(usize, Report) -> Element;

/// Shows step 0, 1 and so on of `view`, one more with each F5.
struct Steps {
    view: View,
    log: Rc<RefCell<Vec<String>>>,
    step: Cell<usize>,
}

impl Component for Steps {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _: &()) {}

    fn update(&mut self, (): (), _: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn on_key(&mut self, key: KeyEvent, _: &mut Context<Self>) -> KeyUpdate {
        if key.code != KeyCode::F(5) {
            return KeyUpdate::unhandled(Update::none());
        }
        self.step.set(self.step.get() + 1);
        KeyUpdate::handled(Update::full())
    }

    fn view(&self, _: &Context<Self>) -> Element {
        let log = self.log.clone();
        let report = Callback::new(move |entry| log.borrow_mut().push(entry));
        (self.view)(self.step.get(), report)
    }
}

struct Shown {
    app: HostedApp<Steps>,
    log: Rc<RefCell<Vec<String>>>,
}

impl Shown {
    fn new(view: View) -> Self {
        let log = Rc::new(RefCell::new(Vec::new()));
        let steps = Steps {
            view,
            log: log.clone(),
            step: Cell::new(0),
        };
        let cell = PixelSize {
            width: 10,
            height: 20,
        };
        let app = App::new().focus_policy(FocusPolicy::Auto);
        let app = HostedApp::new(app, steps, (), HostProfile::new(40, 12, cell), ()).unwrap();
        let mut shown = Self { app, log };
        shown.pump();
        shown
    }

    fn pump(&mut self) {
        while self.app.advance().unwrap() == Wait::Now {
            if let Some(frame) = self.app.frame().unwrap() {
                let generation = frame.generation;
                self.app.presented(generation, PresentOutcome::Presented);
            }
        }
    }

    fn press(&mut self, code: KeyCode) {
        self.app
            .dispatch(HostEvent::Key(KeyEvent::new(code, KeyMods::NONE)));
        self.pump();
    }

    fn step(&mut self) {
        self.press(KeyCode::F(5));
    }

    /// What the app reports when assistive technology activates `id`.
    fn activate(&mut self, id: SemanticNodeId) -> Vec<String> {
        self.log.borrow_mut().clear();
        let action = HostSemanticAction::new(id, HostSemanticActionKind::Activate);
        self.app.dispatch(HostEvent::SemanticAction(action));
        self.pump();
        self.log.borrow().clone()
    }

    fn tree(&self) -> SemanticTree {
        let tree = self.app.semantics();
        let mut seen = HashSet::new();
        assert!(tree.nodes().all(|node| seen.insert(node.id)));
        tree
    }

    fn item(&self, name: &str) -> SemanticNode {
        let tree = self.tree();
        let item = tree.nodes().find(|node| {
            node.selected.is_some() && node.name.as_deref().is_some_and(|n| n.trim() == name)
        });
        item.unwrap_or_else(|| panic!("no item {name:?} in {tree:#?}"))
            .clone()
    }

    fn selected(&self) -> (String, SemanticNodeId) {
        let tree = self.tree();
        let mut items = tree
            .nodes()
            .filter(|node| node.role == SemanticRole::ListItem && node.selected == Some(true));
        let item = items.next().unwrap();
        (item.name.clone().unwrap(), item.id)
    }
}

#[test]
fn activating_a_covered_control_never_presses_what_covers_it() {
    fn button(name: &'static str, report: &Report) -> Element {
        let report = report.clone();
        Button::new(name)
            .on_click(Callback::new(move |_| report.emit(name.into())))
            .into()
    }
    fn named(shown: &Shown, name: &str) -> SemanticNode {
        let tree = shown.tree();
        let mut nodes = tree.nodes();
        nodes
            .find(|node| node.name.as_deref() == Some(name))
            .unwrap()
            .clone()
    }
    let mut shown = Shown::new(|_, report| {
        ZStack::new()
            .child(button("Under", &report))
            .child(button("Cover", &report))
            .into()
    });
    let under = named(&shown, "Under");
    assert!(under.covered);
    // A screen reader does not aim, so it still reaches the control it names.
    assert_eq!(shown.activate(under.id), ["Under"]);

    let mut shown = Shown::new(|_, report| {
        VStack::new()
            .child(button("Under", &report))
            .child(Modal::new().child(button("Close", &report)))
            .into()
    });
    let (under, close) = (named(&shown, "Under"), named(&shown, "Close"));
    assert!(under.covered && close.focused);
    assert!(shown.activate(under.id).is_empty());
    assert!(named(&shown, "Close").focused);
    assert_eq!(shown.activate(close.id), ["Close"]);
}

#[test]
fn filtering_a_palette_changes_the_selected_id_only_with_the_selected_item() {
    let mut shown = Shown::new(|_, report| {
        SearchPalette::new()
            .items(["Apple", "Melon", "Lemon"].map(|name| SearchItem::new(name, ())))
            .activate_on_click(true)
            .on_activate(Callback::new(move |event: SearchEvent<()>| {
                report.emit(event.item.label.to_string())
            }))
            .into()
    });
    let (apple, melon) = (shown.item("Apple").id, shown.item("Melon").id);
    assert_eq!(shown.selected(), ("Apple".into(), apple));

    // Another item takes the first row, the one that was in the second.
    shown.press(KeyCode::Char('m'));
    assert_eq!(shown.selected(), ("Melon".into(), melon));
    shown.press(KeyCode::Char('e'));
    assert_eq!(shown.selected(), ("Melon".into(), melon));

    // A late request for the item that is gone does nothing.
    assert!(shown.tree().node(apple).is_none());
    assert_eq!(shown.activate(apple), [""; 0]);

    shown.press(KeyCode::Backspace);
    shown.press(KeyCode::Backspace);
    assert_eq!(shown.selected(), ("Apple".into(), apple));
    shown.press(KeyCode::Char('m'));
    assert_eq!(shown.activate(melon), ["Melon"]);
}

#[test]
fn a_palette_with_replaced_items_follows_their_values() {
    // An app that searches by itself supplies other items after each keystroke.
    let mut shown = Shown::new(|step, _| {
        let results: &[(&str, &str)] = match step {
            0 => &[("Inbox (3)", "inbox"), ("Drafts", "drafts")],
            1 => &[("Inbox (4)", "inbox"), ("Archive", "archive")],
            _ => &[("Archive", "archive"), ("Inbox (4)", "inbox")],
        };
        SearchPalette::new()
            .match_mode(SearchMatchMode::External)
            .query(step.to_string())
            .items(
                results
                    .iter()
                    .map(|&(label, value)| SearchItem::new(label, value)),
            )
            .into()
    });
    let inbox = shown.selected().1;
    let drafts = shown.item("Drafts").id;
    shown.step();
    assert_eq!(shown.selected(), ("Inbox (4)".into(), inbox));
    let archive = shown.item("Archive").id;
    assert_ne!(archive, drafts);
    shown.step();
    assert_eq!(shown.selected(), ("Archive".into(), archive));
    assert_eq!(shown.item("Inbox (4)").id, inbox);
}

#[test]
fn moved_items_keep_their_ids_in_every_collection() {
    // Only collections that do not know their items' identity get it from the app.
    const ITEMS: [&[(&str, u64)]; 2] = [
        &[("Gone", 1), ("Kept", 2), ("Other", 3)],
        &[("Kept", 2), ("Other", 3), ("New", 4)],
    ];
    let cases: [(&str, View); 11] = [
        ("List", |step, _| {
            let items = ITEMS[step].iter();
            List::new()
                .items(items.map(|&(name, id)| ListItem::new(name).id(id)))
                .into()
        }),
        ("composed List", |step, _| {
            let items = ITEMS[step].iter();
            List::new()
                .items(items.map(|&(name, id)| ListItem::new(name).id(id).content(Text::new(name))))
                .into()
        }),
        ("Tree", |step, _| {
            let items = ITEMS[step].iter();
            Tree::forest(items.map(|&(name, id)| TreeNode::new(name).id(id))).into()
        }),
        ("Tree branches", |step, _| {
            // Without IDs, nodes go by their path.
            let first = TreeNode::new("First").children(["Gone"].map(TreeNode::new));
            let next = TreeNode::new("Next").expanded(true);
            Tree::forest([
                first.expanded(step == 0),
                next.children(["Kept", "Other"].map(TreeNode::new)),
            ])
            .controlled_expansion(true)
            .into()
        }),
        ("FileTree", |step, _| {
            let names: &[&str] = [&["Kept"][..], &["Above", "Kept"]][step];
            let entries = names.iter().map(|&name| FileTreeEntry::file(name));
            FileTree::new("/project")
                .entry_source(FileTreeEntrySource::provided([
                    FileTreeDirectoryListing::new(".", entries),
                ]))
                .change_source(FileTreeChangeSource::Provided(Vec::new()))
                .show_icons(false)
                .into()
        }),
        ("Table", |step, _| {
            let items = ITEMS[step].iter();
            Table::new()
                .rows(items.map(|&(name, id)| TableRow::new([name]).id(id)))
                .columns([TableColumn::new("name", "Name")])
                .selected(Some(0))
                .cursor_column("name")
                .into()
        }),
        ("Tabs", |step, _| {
            let items = ITEMS[step].iter();
            Tabs::new()
                .tabs(items.map(|&(name, id)| Tab::new(name).id(id)))
                .into()
        }),
        ("DraggableTabBar", |step, _| {
            let items = ITEMS[step].iter();
            DraggableTabBar::new()
                .tabs(items.map(|&(name, id)| DraggableTab::new(name).id(id)))
                .into()
        }),
        ("ComboBox", |step, _| {
            ComboBox::new()
                .items(["Gone", "Kept", "Other kept"])
                .query(["", "kept"][step])
                .open(true)
                .into()
        }),
        ("Select", |step, _| {
            let items = ITEMS[step].iter();
            Select::new()
                .choices(items.map(|&(name, id)| Choice::new(id, name)))
                .selected(Some(0))
                .expanded(true)
                .into()
        }),
        ("Radio", |step, _| {
            let items = ITEMS[step].iter();
            Radio::choices(items.map(|&(name, id)| Choice::new(id, name)))
                .selected(Some(0))
                .into()
        }),
    ];
    for (widget, view) in cases {
        let mut shown = Shown::new(view);
        let before = shown.item("Kept");
        shown.step();
        let after = shown.item("Kept");
        assert_ne!(before.bounds, after.bounds, "{widget}");
        assert_eq!(before.id, after.id, "{widget}");
    }

    // An item nobody identified goes by its position, so a counter is still the same item.
    let mut shown = Shown::new(|step, _| {
        List::new()
            .items([ListItem::new(format!("Unread {step}"))])
            .into()
    });
    let counter = shown.item("Unread 0").id;
    shown.step();
    assert_eq!(shown.item("Unread 1").id, counter);
}

#[test]
fn an_id_that_repeats_never_leads_to_the_other_item() {
    let mut shown = Shown::new(|step, report| {
        let rows = [("First copy", 1u64), ("Second copy", 1), ("Single", 2)];
        List::new()
            .items(
                rows[step..]
                    .iter()
                    .map(|&(name, id)| ListItem::new(name).id(id)),
            )
            .on_select(Callback::new(move |event: ListEvent| {
                report.emit(event.index.to_string())
            }))
            .into()
    });
    let copies = [shown.item("First copy").id, shown.item("Second copy").id];
    let single = shown.item("Single").id;
    shown.step();
    for copy in copies {
        assert_eq!(shown.activate(copy), [""; 0]);
    }
    assert_eq!(shown.activate(single), ["1"]);
}

#[test]
fn activating_an_item_out_of_view_acts_on_that_item() {
    let cases: [(&str, View); 4] = [
        ("List", |_, report| {
            List::new()
                .items((0..40).map(|i| ListItem::new(format!("Item {i}"))))
                .selected(Some(15))
                .activate_on_click(true)
                .on_activate(Callback::new(move |event: ListEvent| {
                    report.emit(event.index.to_string())
                }))
                .into()
        }),
        ("Table", |_, report| {
            Table::new()
                .rows((0..40).map(|i| TableRow::new([format!("Item {i}")])))
                .columns([TableColumn::new("name", "Name")])
                .selected(Some(0))
                .cursor_column("name")
                .on_select(Callback::new(move |event: TableEvent| {
                    report.emit(event.index.to_string())
                }))
                .into()
        }),
        ("Tabs", |_, report| {
            Tabs::new()
                .tabs((0..40).map(|i| Tab::new(format!("Item {i}"))))
                .selected(0)
                .on_select(Callback::new(move |event: TabsEvent| {
                    report.emit(event.index.to_string())
                }))
                .into()
        }),
        ("DraggableTabBar", |_, report| {
            DraggableTabBar::new()
                .tabs((0..40).map(|i| DraggableTab::new(format!("Item {i}"))))
                .selected(0)
                .on_select(Callback::new(move |event: TabsEvent| {
                    report.emit(event.index.to_string())
                }))
                .into()
        }),
    ];
    for (widget, view) in cases {
        let mut shown = Shown::new(view);
        shown.press(KeyCode::Tab);
        let item = shown.item("Item 30");
        assert!(!item.in_view, "{widget}");
        assert_eq!(shown.activate(item.id), ["30"], "{widget}");
    }
}

/// Options and days that pass one focus key among them, the way roving focus does.
#[test]
fn roving_focus_moves_to_another_id_and_back() {
    let cases: [(&str, View, [&str; 2], &str); 3] = [
        (
            "Radio",
            |step, report| {
                let choices = [("a", "Paris"), ("b", "Rome"), ("c", "Oslo")];
                Radio::choices(choices.map(|(id, name)| Choice::new(id, name)))
                    .selected([0, 1, 0][step])
                    .focus_key("roving")
                    .on_select(Callback::new(move |event: RadioEvent| {
                        report.emit(event.label.to_string())
                    }))
                    .into()
            },
            ["Paris", "Rome"],
            "Rome",
        ),
        (
            "Radio without IDs",
            |step, report| {
                Radio::new(["Paris", "Rome", "Oslo"])
                    .selected([0, 1, 0][step])
                    .focus_key("roving")
                    .on_select(Callback::new(move |event: RadioEvent| {
                        report.emit(event.label.to_string())
                    }))
                    .into()
            },
            ["Paris", "Rome"],
            "Rome",
        ),
        (
            "DatePicker",
            |step, report| {
                // Both days are in the fifth row, in different months.
                let (month, day) = [(1, 31), (2, 29), (1, 31)][step];
                DatePicker::new()
                    .year(2024)
                    .month(month)
                    .day(day)
                    .focus_key("roving")
                    .on_select(Callback::new(move |event: DateEvent| {
                        report.emit(format!("{}-{}", event.month, event.day))
                    }))
                    .into()
            },
            ["31 January", "29 February"],
            "2-29",
        ),
    ];
    for (widget, view, [first, second], proposal) in cases {
        let mut shown = Shown::new(view);
        let focused = |shown: &Shown, name: &str| {
            let tree = shown.tree();
            let mut nodes = tree.nodes().filter(|node| node.focused);
            let node = nodes.next().unwrap_or_else(|| panic!("{widget}: no focus"));
            assert!(nodes.next().is_none(), "{widget}");
            assert!(
                node.name.as_deref().unwrap().contains(name),
                "{widget}: {node:?}"
            );
            node.id
        };
        let before = focused(&shown, first);

        // The app ignores this proposal, so nothing moves.
        let key = if widget == "DatePicker" {
            KeyCode::PageDown
        } else {
            KeyCode::Down
        };
        shown.press(key);
        assert_eq!(*shown.log.borrow(), [proposal], "{widget}");
        assert_eq!(focused(&shown, first), before, "{widget}");

        shown.step();
        let after = focused(&shown, second);
        assert_ne!(after, before, "{widget}");
        if widget != "DatePicker" {
            assert_eq!(shown.item(first).id, before, "{widget}");
            assert_eq!(shown.activate(before), [first], "{widget}");
        }
        shown.step();
        assert_eq!(focused(&shown, first), before, "{widget}");
    }
}
