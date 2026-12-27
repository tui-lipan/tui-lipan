//! Bound code editor with clickable fold markers and multi-selection editing.
use std::collections::BTreeSet;
use tui_lipan::prelude::*;
use tui_lipan::{
    LineIndex, TextAreaGutter, TextAreaGutterSign, TextAreaLineNumberMode, TextAreaPreset,
    TextPosition,
};

struct CodeEditor;

struct State {
    editor: TextEditor,
    target: String,
    invalid: bool,
    folded: BTreeSet<usize>,
}

impl State {
    fn toggle(&mut self, line: usize, include_parents: bool) {
        let blocks = self.editor.indentation_folds(4);
        let Some(block) = blocks
            .iter()
            .rev()
            .find(|block| block.start == line || (include_parents && block.contains(&line)))
        else {
            return;
        };
        if !self.folded.remove(&block.start) {
            self.folded.insert(block.start);
            let lines = LineIndex::new(self.editor.text());
            let hidden = |cursor| {
                let row = lines.byte_to_position(self.editor.text(), cursor).line;
                row > block.start && row < block.end
            };
            if hidden(self.editor.cursor())
                || self.editor.secondary_cursors().iter().copied().any(hidden)
            {
                self.editor.go_to_position(TextPosition {
                    line: block.start,
                    column: 0,
                });
            }
        }
    }
}

enum Message {
    Edit(TextAreaEvent),
    Toggle(usize),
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
                "fn main() {\n    let name = \"世界\";\n    if !name.is_empty() {\n        println!(\"Hello, {name}!\");\n    }\n}\n",
            ),
            target: String::new(),
            invalid: false,
            folded: BTreeSet::new(),
        }
    }

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        ctx.request_focus("source");
        Update::render()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let state = &ctx.state;
        let editor = &state.editor;
        let lines = LineIndex::new(editor.text());
        let pos = lines.byte_to_position(editor.text(), editor.cursor());
        let blocks = editor.indentation_folds(4);
        let signs = blocks.iter().map(|block| {
            let arrow = if state.folded.contains(&block.start) {
                "▸ "
            } else {
                "▾ "
            };
            TextAreaGutterSign::new(block.start, vec![Span::new(arrow)])
        });
        let gutter = TextAreaGutter::new()
            .line_numbers(TextAreaLineNumberMode::Absolute)
            .signs(signs);
        VStack::new()
            .child(Text::new(
                "Ctrl+G go to   Tab indent   Shift+Tab outdent   Ctrl+/ comment",
            ))
            .child(
                TextArea::bound(editor)
                    .preset(TextAreaPreset::Code)
                    .gutter(gutter)
                    .on_gutter_click(ctx.link().callback(Message::Toggle))
                    .folded_lines(
                        blocks
                            .into_iter()
                            .filter(|block| state.folded.contains(&block.start)),
                    )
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
            .child(Text::new(format!(
                "F2 fold   F3 cursor below   F4 next match   Esc clear   {} cursor(s)",
                1 + editor.secondary_cursors().len()
            )))
            .child(Text::new(if state.invalid {
                "Enter a positive line or line:column, e.g. 2:5"
            } else {
                "Enter to jump   Esc to return   Ctrl+Q to quit"
            }))
            .into()
    }

    fn update(&mut self, msg: Message, ctx: &mut Context<Self>) -> Update {
        match msg {
            Message::Edit(event) => {
                let old = ctx.state.editor.text();
                if old != event.value.as_ref() && old.lines().count() != event.value.lines().count()
                {
                    ctx.state.folded.clear();
                }
                event.apply_to(&mut ctx.state.editor);
            }
            Message::Toggle(line) => {
                ctx.state.toggle(line, false);
                ctx.request_focus("source");
            }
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
            (KeyCode::F(2), _) => {
                let editor = &ctx.state.editor;
                let lines = LineIndex::new(editor.text());
                let pos = lines.byte_to_position(editor.text(), editor.cursor());
                ctx.state.toggle(pos.line, true);
                ctx.request_focus("source");
            }
            (KeyCode::F(3), _) => {
                let editor = &mut ctx.state.editor;
                let lines = LineIndex::new(editor.text());
                let mut cursors = editor.secondary_cursors().to_vec();
                let mut pos = lines.byte_to_position(editor.text(), editor.cursor());
                pos.line += cursors.len() + 1;
                if pos.line < lines.line_count() {
                    cursors.push(lines.position_to_byte(editor.text(), pos));
                    editor.set_secondary_cursors(cursors);
                }
                ctx.request_focus("source");
            }
            (KeyCode::F(4), _) => {
                ctx.state.editor.select_next_occurrence();
                ctx.request_focus("source");
            }
            (KeyCode::Esc, _) => {
                ctx.state.editor.clear_secondary_cursors();
                ctx.state.editor.clear_selection();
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
