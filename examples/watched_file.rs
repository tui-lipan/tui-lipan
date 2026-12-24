//! Edit labels and layout in a file while the app keeps running.
//!
//! cargo run --example watched_file --features file-tree-watch
//!
//! Type a note, then change `examples/assets/watched_file.json` and save it. To leave the
//! checkout clean, pass the path of a copy as the first argument.

use std::path::PathBuf;

use serde::Deserialize;
use tui_lipan::prelude::*;
use tui_lipan::{FileChange, WatchedFile};

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    title: String,
    add_label: String,
    side_by_side: bool,
    list_first: bool,
}

impl Default for View {
    fn default() -> Self {
        Self {
            title: "Notes".to_owned(),
            add_label: "Add".to_owned(),
            side_by_side: false,
            list_first: false,
        }
    }
}

fn parse(text: &str) -> serde_json::Result<View> {
    serde_json::from_str(text)
}

pub struct Notes {
    pub view_path: PathBuf,
    /// Read and watch the file. Otherwise show the embedded view and never touch the file.
    pub live: bool,
}

pub struct State {
    view: WatchedFile<View>,
    draft: TextInput,
    notes: Vec<String>,
}

#[derive(Clone, Debug)]
pub enum Msg {
    View(FileChange<View>),
    Draft(InputEvent),
    Add,
}

impl Component for Notes {
    type Properties = ();
    type State = State;
    type Message = Msg;

    fn create_state(&self, _props: &()) -> State {
        // The file may have been invalid when this was compiled, so keep a fallback in Rust.
        let embedded = parse(include_str!("assets/watched_file.json")).unwrap_or_default();
        State {
            view: WatchedFile::new(&self.view_path, embedded, parse),
            draft: TextInput::new(""),
            notes: Vec::new(),
        }
    }

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        if !self.live {
            return Update::none();
        }
        ctx.state.view.load();
        Update::full_with_command(ctx.state.view.watch(ctx.link(), Msg::View))
    }

    fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
        match msg {
            Msg::View(change) => {
                return if ctx.state.view.apply(change) {
                    Update::full()
                } else {
                    Update::none()
                };
            }
            Msg::Draft(event) => event.apply_to(&mut ctx.state.draft),
            Msg::Add => {
                ctx.state.notes.push(ctx.state.draft.text().to_owned());
                ctx.state.draft.clear();
            }
        }
        Update::render()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let view = ctx.state.view.value();
        let link = ctx.link();

        // Keys keep each control's identity when the file moves it.
        let editor = VStack::new()
            .child(
                Input::bound(&ctx.state.draft)
                    .on_change(link.callback(Msg::Draft))
                    .on_submit(link.callback(|_| Msg::Add))
                    .key("draft"),
            )
            .child(
                Button::new(view.add_label.clone())
                    .on_click(link.callback(|_| Msg::Add))
                    .key("add"),
            )
            .key("editor");
        let list = List::new()
            .items(
                ctx.state
                    .notes
                    .iter()
                    .map(|note| ListItem::new(note.as_str())),
            )
            .key("notes");
        let panes = if view.list_first {
            [list, editor]
        } else {
            [editor, list]
        };
        let body: Element = if view.side_by_side {
            HStack::new().children(panes).into()
        } else {
            VStack::new().children(panes).into()
        };

        let error = ctx.state.view.error().map(ToString::to_string);
        Frame::new()
            .title(view.title.clone())
            .footer_left(error.unwrap_or_default())
            .child(body)
            .into()
    }
}

fn main() -> Result<()> {
    let default_path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/examples/assets/watched_file.json"
    );
    let view_path = std::env::args_os()
        .nth(1)
        .unwrap_or_else(|| default_path.into())
        .into();
    App::new()
        .mount(Notes {
            view_path,
            live: cfg!(debug_assertions),
        })
        .run()
}
