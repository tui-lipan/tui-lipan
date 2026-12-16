//! Bound code editor with a one-based line and column prompt.
use tui_lipan::prelude::*;
use tui_lipan::{LineIndex, TextAreaPreset, TextPosition};

struct CodeEditor;

struct State {
    editor: TextEditor,
    target: String,
    invalid: bool,
}

enum Message {
    Edit(TextAreaEvent),
    Target(InputEvent),
    Jump(InputEvent),
}

fn parse_position(value: &str) -> Option<TextPosition> {
    let (line, column) = value.split_once(':').unwrap_or((value, "1"));
    Some(TextPosition {
        line: line.trim().parse::<usize>().ok()?.checked_sub(1)?,
        column: column.trim().parse::<usize>().ok()?.checked_sub(1)?,
    })
}

impl Component for CodeEditor {
    type Properties = ();
    type State = State;
    type Message = Message;

    fn create_state(&self, _: &()) -> State {
        State {
            editor: TextEditor::new(
                "fn main() {\n    let name = \"世界\";\n    println!(\"Hello, {name}!\");\n}\n",
            ),
            target: String::new(),
            invalid: false,
        }
    }

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        ctx.request_focus("source");
        Update::render()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let state = &ctx.state;
        let editor = &state.editor;
        let pos = LineIndex::new(editor.text()).byte_to_position(editor.text(), editor.cursor());
        VStack::new()
            .child(Text::new(
                "Ctrl+G go to   Tab indent   Shift+Tab outdent   Ctrl+/ comment",
            ))
            .child(
                TextArea::bound(editor)
                    .preset(TextAreaPreset::Code)
                    .line_comment("//")
                    .border(true)
                    .on_change(ctx.link().callback(Message::Edit))
                    .automation_id("source")
                    .key("source"),
            )
            .child(
                HStack::new()
                    .height(Length::Px(1))
                    .child(Text::new(format!(
                        "Ln {}  Col {}   Go to ",
                        pos.line + 1,
                        pos.column + 1
                    )))
                    .child(
                        Input::new(state.target.clone())
                            .border(false)
                            .placeholder("line:column")
                            .on_change(ctx.link().callback(Message::Target))
                            .on_submit(ctx.link().callback(Message::Jump))
                            .automation_id("target")
                            .key("target"),
                    ),
            )
            .child(Text::new(if state.invalid {
                "Enter a positive line or line:column, e.g. 2:5"
            } else {
                "Enter to jump   Esc to return   Ctrl+Q to quit"
            }))
            .into()
    }

    fn update(&mut self, msg: Message, ctx: &mut Context<Self>) -> Update {
        match msg {
            Message::Edit(event) => event.apply_to(&mut ctx.state.editor),
            Message::Target(event) => {
                ctx.state.target = event.value.to_string();
                ctx.state.invalid = false;
            }
            Message::Jump(event) => {
                if let Some(position) = parse_position(&event.value) {
                    ctx.state.editor.go_to_position(position);
                    ctx.state.target.clear();
                    ctx.state.invalid = false;
                    ctx.request_focus("source");
                } else {
                    ctx.state.invalid = true;
                }
            }
        }
        Update::render()
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        match (key.code, key.mods) {
            (KeyCode::Char('g'), KeyMods::CTRL) => ctx.request_focus("target"),
            (KeyCode::Esc, _) => {
                ctx.state.invalid = false;
                ctx.request_focus("source");
            }
            _ => return KeyUpdate::unhandled(Update::none()),
        }
        KeyUpdate::handled(Update::render())
    }
}

fn main() -> Result<()> {
    App::new().title("Code editor").mount(CodeEditor).run()
}
