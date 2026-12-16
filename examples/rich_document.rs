//! An offline asset review. Run with `--features markdown,image` for pixels
//! or just `--features markdown` for the text-only edition.
use std::sync::Arc;
use tui_lipan::prelude::*;
use tui_lipan::{
    AnimationFrame, AsciiCanvasBuffer, AsciiPlayback, DocumentImage, DocumentImageResolver,
    DocumentLineNumberMode,
};

const ARTICLE: &str = r#"# The Lipan mark · 印

A small mark has to work at two scales. Resize this page to compare the edges and the whitespace.

![01  App icon](asset:icon)

## Reading the wordmark

![02  Horizontal lockup](asset:wordmark)

The print proof is still pending. Its label stays available as a link.

![03  Print proof](asset:proof)

[Project home](https://tui-lipan.dev)"#;

const ACCENT: Color = Color::Rgb(77, 202, 183);

struct Review {
    catalog: DocumentImageResolver,
    has_images: bool,
    activity: Arc<FrameSequence>,
}

impl Review {
    fn new() -> Self {
        // Use an explicit allowlist. No URLs or document-supplied paths are opened.
        let icon =
            DocumentImage::from_bytes(&include_bytes!("../assets/favicon/favicon-96x96.png")[..])
                .map(|image| image.max_size((14, 7)));
        let wordmark =
            DocumentImage::from_bytes(&include_bytes!("../assets/tui-lipan-logo.png")[..])
                .map(|image| image.max_size((42, 8)));
        let has_images = icon.is_some() || wordmark.is_some();
        let catalog = DocumentImageResolver::new(move |url| match url {
            "asset:icon" => icon.clone(),
            "asset:wordmark" => wordmark.clone(),
            _ => None,
        });
        let activity = [0, 1, 2, 3, 2, 1]
            .into_iter()
            .map(|lit| {
                let mut cells = AsciiCanvasBuffer::new(4, 1);
                cells.fill_char('·');
                cells.set_char(lit, 0, '◆');
                AnimationFrame::new(cells).duration(200)
            })
            .collect();
        Self {
            catalog,
            has_images,
            activity: Arc::new(activity),
        }
    }
}

struct State {
    expanded: bool,
    status: String,
    selected: usize,
    target: Option<usize>,
}

#[derive(Clone)]
enum Msg {
    Toggle,
    Inspect(DocumentClickEvent),
    Jump(ListEvent),
}

impl Component for Review {
    type Properties = ();
    type State = State;
    type Message = Msg;

    fn create_state(&self, _: &()) -> State {
        State {
            expanded: true,
            status: "Click a label to inspect its destination".into(),
            selected: 0,
            target: None,
        }
    }

    fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
        match msg {
            Msg::Toggle => ctx.state.expanded = !ctx.state.expanded,
            Msg::Inspect(click) => {
                ctx.state.status = format!(
                    "Line {}  /  {}",
                    click.source_line + 1,
                    click.link.as_deref().unwrap_or("Body text")
                );
            }
            Msg::Jump(row) => {
                ctx.state.selected = row.index;
                ctx.state.target = [4, 8, 12].get(row.index).copied();
            }
        }
        Update::full()
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        match key.code {
            KeyCode::Char('p') => KeyUpdate::handled(self.update(Msg::Toggle, ctx)),
            KeyCode::Char('q') | KeyCode::Esc => {
                ctx.quit();
                KeyUpdate::handled(Update::none())
            }
            _ => KeyUpdate::unhandled(Update::none()),
        }
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let accent = Style::new().fg(ACCENT).bold();
        let mut doc = DocumentView::new(ARTICLE)
            .markdown()
            .line_numbers(self.has_images || ctx.state.expanded)
            .line_number_mode(DocumentLineNumberMode::Source)
            .line_number_content_gap(1)
            .scrollbar(true)
            .focusable(true)
            .on_click(ctx.link().callback(Msg::Inspect));
        if self.has_images && ctx.state.expanded {
            doc = doc.image_resolver(self.catalog.clone());
        }
        if let Some(line) = ctx.state.target {
            doc = doc.scroll_to_source_line(line);
        }
        let mut body = HStack::new().gap(1).child(
            Frame::new()
                .title(" Style notes ")
                .border(true)
                .border_style(BorderStyle::Rounded)
                .padding((0, 1))
                .child(doc.key("article")),
        );
        let (mode, toggle, help) = if self.has_images {
            (
                if ctx.state.expanded {
                    "Previews"
                } else {
                    "Links"
                },
                "Toggle images",
                "Tab focus  ↑↓ scroll  p images  q quit",
            )
        } else {
            (
                if ctx.state.expanded {
                    "Numbered links"
                } else {
                    "Links"
                },
                "Line numbers",
                "Tab focus  ↑↓ scroll  p numbers  q quit",
            )
        };
        if ctx.viewport().w >= 74 && ctx.viewport().h >= 14 {
            let list = List::new()
                .selection_symbol(Some("› "))
                .unselected_symbol(Some("  "))
                .selection_symbol_style(accent)
                .selection_full_width(true)
                .selected(ctx.state.selected)
                .on_select(ctx.link().callback(Msg::Jump))
                .item(ListItem::new("Icon").numbered(1))
                .item(ListItem::new("Wordmark").numbered(2))
                .item(ListItem::new("Proof").numbered(3).description("DRAFT"))
                .item(ListItem::divider("View"))
                .item(
                    ListItem::new(toggle)
                        .disabled(true)
                        .content(Button::new(toggle).on_click(ctx.link().callback(|_| Msg::Toggle)))
                        .content_height(3),
                );
            body = body.child(
                Frame::new()
                    .title(" Contents ")
                    .border(true)
                    .border_style(BorderStyle::Rounded)
                    .width(Length::Px(24))
                    .padding((1, 1))
                    .child(list),
            );
        }
        let title = HStack::new()
            .height(Length::Px(1))
            .gap(1)
            .child(
                AsciiCanvas::from_sequence(self.activity.clone())
                    .playback(AsciiPlayback::Loop)
                    .style(accent),
            )
            .child(Text::new("ASSET REVIEW").style(accent))
            .child(Spacer::new())
            .child(Text::new(mode).style(Style::new().bold()));
        ui! {
            VStack::new().gap(0).padding((0, 1)) => {
                title,
                body,
                Text::new(&*ctx.state.status).height(Length::Px(1)).overflow(Overflow::Ellipsis),
                Text::new(help).style(Style::new().dim()).height(Length::Px(1)),
            }
        }
    }
}

fn main() -> Result<()> {
    App::new()
        .title("Lipan · Asset review")
        .mount(Review::new())
        .run()
}
