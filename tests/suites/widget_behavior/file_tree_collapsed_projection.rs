//! A collapsed `FileTree` directory omits its subtree. These tests pin the user-visible
//! contract that optimization must not break: a collapsed directory still
//! expands, and its contents still appear.

use tui_lipan::FileTreeDirectoryListing;
use tui_lipan::TestBackend;
use tui_lipan::core::event::{KeyCode, KeyEvent, KeyMods};
use tui_lipan::prelude::*;

struct RemoteTree;

fn listings() -> Vec<FileTreeDirectoryListing> {
    vec![
        FileTreeDirectoryListing::new(
            ".",
            [
                FileTreeEntry::directory("src"),
                FileTreeEntry::file("README.md"),
            ],
        ),
        FileTreeDirectoryListing::new("src", [FileTreeEntry::file("main.rs")]),
        FileTreeDirectoryListing::new("empty", Vec::new()),
    ]
}

impl Component for RemoteTree {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        FileTree::new("/remote/repo")
            .entry_source(FileTreeEntrySource::Provided(listings()))
            .show_icons(false)
            .key("tree")
    }
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyMods::NONE)
}

fn visible_text(backend: &TestBackend<RemoteTree>) -> String {
    backend.capture_frame().plain_text()
}

#[test]
fn collapsed_directory_expands_and_reveals_its_children() {
    let mut backend = TestBackend::new(RemoteTree);
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 12,
    });
    backend.render();

    let collapsed = visible_text(&backend);
    assert!(collapsed.contains("src"), "collapsed frame:\n{collapsed}");
    assert!(
        collapsed.contains("README.md"),
        "collapsed frame:\n{collapsed}"
    );
    assert!(
        !collapsed.contains("main.rs"),
        "a collapsed directory must not render its children:\n{collapsed}"
    );

    backend.focus_next();
    // Move the cursor off the root row onto `src`, then expand it.
    backend.send_key(key(KeyCode::Down)).unwrap();
    backend.send_key(key(KeyCode::Right)).unwrap();
    backend.render();

    let expanded = visible_text(&backend);
    assert!(
        expanded.contains("main.rs"),
        "expanding a collapsed directory must materialize its children:\n{expanded}"
    );

    // And collapsing again must hide them, proving the placeholder round-trips.
    backend.send_key(key(KeyCode::Left)).unwrap();
    backend.render();

    let recollapsed = visible_text(&backend);
    assert!(
        !recollapsed.contains("main.rs"),
        "collapsing must hide children again:\n{recollapsed}"
    );
    assert!(recollapsed.contains("src"), "frame:\n{recollapsed}");
}

struct Workspace {
    controlled: bool,
}

enum Msg {
    Listings(Vec<FileTreeDirectoryListing>),
    Activated(FileTreeEvent),
}

impl Component for Workspace {
    type Message = Msg;
    type Properties = ();
    type State = (Vec<FileTreeDirectoryListing>, Vec<String>);

    fn create_state(&self, _: &()) -> Self::State {
        (listings(), Vec::new())
    }

    fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
        match msg {
            Msg::Listings(listings) => ctx.state.0 = listings,
            Msg::Activated(event) => ctx.state.1.push(event.path.to_string()),
        }
        Update::full()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let tree = FileTree::new("/remote/repo")
            .entry_source(FileTreeEntrySource::Provided(ctx.state.0.clone()))
            .show_root(false)
            .initial_expanded_paths(["src", "docs"])
            .on_activate(ctx.link().callback(Msg::Activated));
        if self.controlled {
            tree.expanded_paths(["/remote/repo/src"]).key("workspace")
        } else {
            tree.key("workspace")
        }
    }
}

#[test]
fn inserted_and_repaired_branches_keep_a_scrolled_selection_and_its_activation_path() {
    let mut backend = TestBackend::new(Workspace { controlled: false });
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 4,
    });
    backend.render();
    backend.focus_next();
    backend.send_key(key(KeyCode::Down)).unwrap();

    let mut updated = listings();
    updated[0] = FileTreeDirectoryListing::new(
        ".",
        [
            FileTreeEntry::directory("docs"),
            FileTreeEntry::directory("src"),
        ],
    );
    updated.push(FileTreeDirectoryListing::error("docs", "offline"));
    backend.dispatch(Msg::Listings(updated.clone())).unwrap();
    backend.render();
    assert!(backend.capture_frame().plain_text().contains("offline"));
    backend.send_key(key(KeyCode::Enter)).unwrap();

    updated[3] = FileTreeDirectoryListing::new(
        "docs",
        (0..20).map(|i| FileTreeEntry::file(format!("page{i}"))),
    );
    backend.dispatch(Msg::Listings(updated.clone())).unwrap();
    backend.render();
    let scrolled = backend.capture_frame().plain_text();
    assert!(scrolled.contains("main.rs"), "{scrolled}");
    backend.send_key(key(KeyCode::Enter)).unwrap();

    updated[1] = FileTreeDirectoryListing::new(
        "src",
        [
            FileTreeEntry::file("lib.rs"),
            FileTreeEntry::file("main.rs"),
        ],
    );
    backend.dispatch(Msg::Listings(updated)).unwrap();
    backend.render();
    let scrolled = backend.capture_frame().plain_text();
    assert!(
        scrolled.contains("lib.rs") && scrolled.contains("main.rs"),
        "{scrolled}"
    );
    backend.send_key(key(KeyCode::Enter)).unwrap();
    assert_eq!(backend.state().1, ["/remote/repo/src/main.rs"; 3]);
}

#[test]
fn rejected_collapse_keeps_the_controlled_child_visible_and_selectable() {
    let mut backend = TestBackend::new(Workspace { controlled: true });
    backend.render();
    backend.focus_next();
    backend.send_key(key(KeyCode::Left)).unwrap();
    backend.render();
    assert!(backend.capture_frame().plain_text().contains("main.rs"));
    backend.send_key(key(KeyCode::Down)).unwrap();
    backend.send_key(key(KeyCode::Enter)).unwrap();
    assert_eq!(backend.state().1, ["/remote/repo/src/main.rs"]);
}
