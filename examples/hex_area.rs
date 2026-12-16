use tui_lipan::prelude::*;
use tui_lipan::{HexArea, HexAreaCursorEvent, HexAreaDeltaEvent, HexBuffer};

struct HexAreaDemo;

#[derive(Default)]
struct State {
    bytes: HexBuffer,
    cursor: usize,
    anchor: Option<usize>,
    top_byte: usize,
    status: String,
}

#[derive(Clone, Debug)]
enum Msg {
    Cursor(HexAreaCursorEvent),
    Changed(HexAreaDeltaEvent),
    Scrolled(ScrollEvent),
}

// Keep the first visible byte stable when a resize changes the row width.
fn row_width(width: u16) -> u16 {
    match width {
        79.. => 16,
        47.. => 8,
        21.. => 4,
        _ => (width.saturating_sub(3) / 3).clamp(1, 4),
    }
}

impl Component for HexAreaDemo {
    type Message = Msg;
    type Properties = ();
    type State = State;

    fn create_state(&self, _props: &Self::Properties) -> Self::State {
        let bytes = (0u8..=255).collect::<Vec<_>>();
        State {
            bytes: HexBuffer::new(bytes),
            cursor: 0,
            anchor: None,
            top_byte: 0,
            status: "Arrows move, hex keys edit, Insert/Delete modify bytes".to_string(),
        }
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let width = ctx.viewport().w;
        let step = row_width(width);
        let selected_count = ctx
            .state
            .anchor
            .map(|anchor| {
                let start = anchor.min(ctx.state.cursor);
                let end = anchor.max(ctx.state.cursor);
                end.saturating_sub(start).saturating_add(1)
            })
            .unwrap_or(0);

        Frame::new()
            .title("HexArea Binary Inspector")
            .border(true)
            .padding(1)
            .child(
                VStack::new()
                    .gap(1)
                    .child(
                        HexArea::default()
                            .buffer(ctx.state.bytes.clone())
                            .cursor(ctx.state.cursor)
                            .anchor(ctx.state.anchor)
                            .scroll_offset(Some(ctx.state.top_byte / usize::from(step)))
                            .bytes_per_row(step)
                            .read_only(false)
                            .show_ascii(width >= 21)
                            .show_offsets(width >= 31)
                            .uppercase_hex(true)
                            .height(Length::Flex(1))
                            .on_cursor_change(ctx.link().callback(Msg::Cursor))
                            .on_delta(ctx.link().callback(Msg::Changed))
                            .on_scroll(ctx.link().callback(Msg::Scrolled))
                            .automation_id("bytes")
                            .semantic_name("Binary data"),
                    )
                    .child(Text::new(format!(
                        "Offset {}  Selected {}  Bytes {}",
                        ctx.state.cursor,
                        selected_count,
                        ctx.state.bytes.len()
                    )))
                    .child(Text::new(format!("Status: {}", ctx.state.status))),
            )
            .into()
    }

    fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        match msg {
            Msg::Cursor(event) => {
                ctx.state.cursor = event.cursor;
                ctx.state.anchor = event.anchor;
                Update::render()
            }
            Msg::Changed(event) => {
                ctx.state.bytes = event.buffer;
                ctx.state.cursor = event.cursor;
                ctx.state.anchor = event.anchor;
                let event = event.edit;
                let byte =
                    |value: Option<u8>| value.map_or_else(|| "--".into(), |b| format!("{b:02X}"));
                ctx.state.status = format!(
                    "{:?} at {}  {} → {}",
                    event.kind,
                    event.index,
                    byte(event.before),
                    byte(event.after)
                );
                Update::render()
            }
            Msg::Scrolled(event) => {
                ctx.state.top_byte = event.offset * usize::from(row_width(ctx.viewport().w));
                Update::render()
            }
        }
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        if matches!(key.code, KeyCode::Char('q')) {
            ctx.quit();
            return KeyUpdate::handled(Update::render());
        }
        KeyUpdate::unhandled(Update::none())
    }
}

fn main() -> Result<()> {
    App::new()
        .title("tui-lipan - HexArea")
        .mount(HexAreaDemo)
        .run()
}
