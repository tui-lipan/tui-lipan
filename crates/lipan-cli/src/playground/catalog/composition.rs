use tui_lipan::prelude::*;

use super::{WidgetId, WidgetMeta, choice::ChoiceDemo};

pub(super) const EFFECT_SCOPE: WidgetMeta = WidgetMeta {
    id: WidgetId::EffectScope,
    name: "EffectScope",
    category: "Layout",
    summary: "Apply a color effect to a subtree",
    keywords: "effect tint dim lighten color",
    create: || {
        ChoiceDemo::boxed(
            ("Label", "Background task"),
            "Effect",
            &["Dim", "Lighten"],
            &[true, false],
            3,
            |text, dim| {
                let scope = EffectScope::new();
                let scope = if dim {
                    scope.dim_by(0.45)
                } else {
                    scope.lighten_by(0.45)
                };
                scope
                    .child(Text::new(text).style(Style::new().fg(Color::Cyan)))
                    .into()
            },
            |text, dim| {
                let method = if dim { "dim_by" } else { "lighten_by" };
                format!(
                    "EffectScope::new()\n    .{method}(0.45)\n    .child(Text::new({text:?}).style(Style::new().fg(Color::Cyan)))"
                )
            },
        )
    },
};

pub(super) const ANIMATED: WidgetMeta = WidgetMeta {
    id: WidgetId::Animated,
    name: "Animated",
    category: "Layout",
    summary: "Preview opacity at a fixed point in a fade",
    keywords: "transition fade animation opacity",
    create: || {
        ChoiceDemo::boxed(
            ("Label", "Now playing"),
            "Opacity",
            &["75%", "50%", "25%"],
            &[0.75_f32, 0.5, 0.25],
            3,
            |text, alpha| {
                Animated::new(Text::new(text).style(Style::new().fg(Color::White)))
                    .opacity(alpha)
                    .opacity_target(Color::Black)
                    .duration(0)
                    .into()
            },
            |text, alpha| {
                format!(
                    "Animated::new(Text::new({text:?}).style(Style::new().fg(Color::White)))\n    .opacity({alpha})\n    .opacity_target(Color::Black)\n    .duration(0)"
                )
            },
        )
    },
};

pub(super) const MOUSE_REGION: WidgetMeta = WidgetMeta {
    id: WidgetId::MouseRegion,
    name: "MouseRegion",
    category: "Layout",
    summary: "Hover over the label to see its pointer style",
    keywords: "hover pointer mouse region highlight",
    create: || {
        ChoiceDemo::boxed(
            ("Label", "Hover over this row"),
            "Hover",
            &["Reverse", "Underline"],
            &[true, false],
            3,
            |text, reverse| {
                MouseRegion::new()
                    .hover_style(if reverse {
                        Style::new().reverse()
                    } else {
                        Style::new().underline()
                    })
                    .child(Text::new(text))
                    .into()
            },
            |text, reverse| {
                let method = if reverse { "reverse" } else { "underline" };
                format!(
                    "MouseRegion::new()\n    .hover_style(Style::new().{method}())\n    .child(Text::new({text:?}))"
                )
            },
        )
    },
};

pub(super) const THEME_PROVIDER: WidgetMeta = WidgetMeta {
    id: WidgetId::ThemeProvider,
    name: "ThemeProvider",
    category: "Layout",
    summary: "Override the theme for one button",
    keywords: "theme palette scope colors",
    create: || {
        ChoiceDemo::boxed(
            ("Button", "Save changes"),
            "Theme",
            &["Dracula", "Nord"],
            &[true, false],
            3,
            |text, dracula| {
                ThemeProvider::new(if dracula {
                    Theme::dracula()
                } else {
                    Theme::nord()
                })
                .child(Button::filled(text).focusable(false))
                .into()
            },
            |text, dracula| {
                let theme = if dracula { "dracula" } else { "nord" };
                format!(
                    "ThemeProvider::new(Theme::{theme}())\n    .child(Button::filled({text:?}).focusable(false))"
                )
            },
        )
    },
};

struct Greeting;

impl Component for Greeting {
    type Properties = &'static str;
    type Message = ();
    type State = ();

    fn create_state(&self, _: &Self::Properties) {}
    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }
    fn view(&self, ctx: &Context<Self>) -> Element {
        let name = ctx.use_context::<String>().unwrap_or_default();
        Text::new(format!("{}, {name}", ctx.props)).into()
    }
}

pub(super) const CONTEXT_PROVIDER: WidgetMeta = WidgetMeta {
    id: WidgetId::ContextProvider,
    name: "ContextProvider",
    category: "Layout",
    summary: "Pass a name to a child through typed context",
    keywords: "context child provider component data",
    create: || {
        ChoiceDemo::boxed(
            ("Name", "Ada"),
            "Greeting",
            &["Welcome", "Hello"],
            &["Welcome", "Hello"],
            3,
            |name, greeting| {
                ContextProvider::new(name.to_owned())
                    .child(child(|| Greeting, greeting))
                    .into()
            },
            |name, greeting| {
                format!(
                    r#"{{
    struct Greeting;
    impl Component for Greeting {{
        type Properties = &'static str;
        type Message = ();
        type State = ();

        fn create_state(&self, _: &Self::Properties) {{}}
        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {{
            Update::none()
        }}
        fn view(&self, ctx: &Context<Self>) -> Element {{
            let name = ctx.use_context::<String>().unwrap_or_default();
            Text::new(format!("{{}}, {{name}}", ctx.props)).into()
        }}
    }}
    ContextProvider::new({name:?}.to_owned())
        .child(child(|| Greeting, {greeting:?}))
}}"#
                )
            },
        )
    },
};

pub(super) const ASCII_CANVAS: WidgetMeta = WidgetMeta {
    id: WidgetId::AsciiCanvas,
    name: "AsciiCanvas",
    category: "Display",
    summary: "Draw a small banner from rows of text",
    keywords: "ascii art sprite canvas banner",
    create: || {
        ChoiceDemo::boxed(
            ("Message", "Launch"),
            "Rule",
            &["Double", "Dotted"],
            &["============", "............"],
            4,
            |text, rule| AsciiCanvas::new([rule, text, rule]).into(),
            |text, rule| {
                format!("AsciiCanvas::new([\n    {rule:?},\n    {text:?},\n    {rule:?},\n])")
            },
        )
    },
};

pub(super) const CUSTOM_WIDGET: WidgetMeta = WidgetMeta {
    id: WidgetId::CustomWidget,
    name: "CustomWidget",
    category: "Input",
    summary: "Draw a named label directly on a custom canvas",
    keywords: "custom canvas cells drawing label",
    create: || {
        ChoiceDemo::boxed(
            ("Label", "On air"),
            "Ink",
            &["Red", "Green"],
            &[Color::Red, Color::Green],
            3,
            |text, color| {
                let label = text.to_owned();
                CustomWidget::new(move |canvas| {
                    canvas.text(0, 0, &label, Style::new().fg(color).bold())
                })
                .width(Length::Flex(1))
                .semantic_name(text)
                .into()
            },
            |text, color| {
                format!(
                    "CustomWidget::new(|canvas| {{\n    canvas.text(0, 0, {text:?}, Style::new().fg(Color::{color:?}).bold());\n}})\n.width(Length::Flex(1))\n.semantic_name({text:?})"
                )
            },
        )
    },
};

// Both ends of the gesture stay in this example. The payload is local and
// dropping it has no effect on files or other application state.
fn drag_pair(source: &str, target: &str, snapshot: bool, outline: bool) -> Element {
    let payload = source.to_owned();
    let drag = DragSource::new()
        .drag_group("cards")
        .drag_threshold(2, 1)
        .on_drag_start(move |_| Some(Box::new(payload.clone())))
        .child(Text::new(source));
    let drag = if snapshot {
        drag.preview_snapshot().hide_source_while_dragging(false)
    } else {
        drag.preview_label("Card")
    };
    let drop = DropTarget::new()
        .accept_group("cards")
        .on_drop(Callback::new(|_| {}))
        .child(
            VStack::new()
                .padding(1)
                .height(Length::Px(3))
                .child(Text::new(target)),
        );
    let drop = if outline {
        drop.highlight_placeholder(Style::new().fg(Color::Cyan))
    } else {
        drop.highlight_overlay(Style::new().reverse())
    };
    VStack::new().gap(1).child(drag).child(drop).into()
}

fn drag_code(source: &str, target: &str, snapshot: bool, outline: bool) -> String {
    let preview = if snapshot {
        "preview_snapshot().hide_source_while_dragging(false)"
    } else {
        "preview_label(\"Card\")"
    };
    let highlight = if outline {
        "highlight_placeholder(Style::new().fg(Color::Cyan))"
    } else {
        "highlight_overlay(Style::new().reverse())"
    };
    format!(
        r#"VStack::new()
    .gap(1)
    .child(DragSource::new()
        .drag_group("cards")
        .drag_threshold(2, 1)
        .on_drag_start(|_| Some(Box::new({source:?}.to_owned())))
        .{preview}
        .child(Text::new({source:?})))
    .child(DropTarget::new()
        .accept_group("cards")
        .on_drop(Callback::new(|_| {{}}))
        .{highlight}
        .child(VStack::new().padding(1).height(Length::Px(3))
            .child(Text::new({target:?}))))"#
    )
}

pub(super) const DRAG_SOURCE: WidgetMeta = WidgetMeta {
    id: WidgetId::DragSource,
    name: "DragSource",
    category: "Input",
    summary: "Drag a card to try two preview styles",
    keywords: "drag source pointer payload snapshot preview",
    create: || {
        ChoiceDemo::boxed(
            ("Card", "Drag this card"),
            "Preview",
            &["Snapshot", "Label"],
            &[true, false],
            5,
            |text, snapshot| drag_pair(text, "Drop here", snapshot, false),
            |text, snapshot| drag_code(text, "Drop here", snapshot, false),
        )
    },
};

pub(super) const DROP_TARGET: WidgetMeta = WidgetMeta {
    id: WidgetId::DropTarget,
    name: "DropTarget",
    category: "Input",
    summary: "Drag over a destination to preview its highlight",
    keywords: "drop target accept highlight drag pointer",
    create: || {
        ChoiceDemo::boxed(
            ("Target", "Drop here"),
            "Highlight",
            &["Overlay", "Outline"],
            &[false, true],
            5,
            |text, outline| drag_pair("Drag this card", text, true, outline),
            |text, outline| drag_code("Drag this card", text, true, outline),
        )
    },
};

struct Counter;

impl Component for Counter {
    type Properties = (String, u8);
    type Message = ();
    type State = usize;

    fn create_state(&self, _: &Self::Properties) -> usize {
        0
    }
    fn update(&mut self, _: (), ctx: &mut Context<Self>) -> Update {
        ctx.state += 1;
        Update::render()
    }
    fn view(&self, ctx: &Context<Self>) -> Element {
        let (label, key) = &ctx.props;
        let code = KeyCode::F(*key);
        let marker = if ctx.has_focus_within_key("recorder") {
            "●"
        } else {
            "○"
        };
        VStack::new()
            .child(Text::new(format!(
                "{marker} {label} F{key} · {}",
                ctx.state
            )))
            .child(
                KeyCapture::new()
                    .on_key(
                        ctx.link()
                            .key_handler(move |event| event.is(code).then_some(())),
                    )
                    .key("recorder"),
            )
            .into()
    }
}

pub(super) const KEY_CAPTURE: WidgetMeta = WidgetMeta {
    id: WidgetId::KeyCapture,
    name: "KeyCapture",
    category: "Input",
    summary: "Tab to the recorder and count a function key",
    keywords: "keyboard shortcut recorder capture key",
    create: || {
        ChoiceDemo::boxed(
            ("Prompt", "Press"),
            "Key",
            &["F2", "F3"],
            &[2_u8, 3],
            3,
            |text, key| child(|| Counter, (text.to_owned(), key)),
            |text, key| {
                format!(
                    r#"{{
    struct Counter;
    impl Component for Counter {{
        type Properties = (String, u8);
        type Message = ();
        type State = usize;

        fn create_state(&self, _: &Self::Properties) -> usize {{ 0 }}
        fn update(&mut self, _: (), ctx: &mut Context<Self>) -> Update {{
            ctx.state += 1;
            Update::render()
        }}
        fn view(&self, ctx: &Context<Self>) -> Element {{
            let (label, key) = &ctx.props;
            let code = KeyCode::F(*key);
            let marker = if ctx.has_focus_within_key("recorder") {{ "●" }} else {{ "○" }};
            VStack::new()
                .child(Text::new(format!("{{marker}} {{label}} F{{key}} · {{}}", ctx.state)))
                .child(KeyCapture::new().on_key(ctx.link().key_handler(
                    move |event| event.is(code).then_some(())
                )).key("recorder"))
                .into()
        }}
    }}
    child(|| Counter, ({text:?}.to_owned(), {key}))
}}"#
                )
            },
        )
    },
};

pub(super) const FIELD: WidgetMeta = WidgetMeta {
    id: WidgetId::Field,
    name: "Field",
    category: "Input",
    summary: "Show help or a validation error below a field",
    keywords: "field label form help validation error",
    create: || {
        ChoiceDemo::boxed(
            ("Label", "Project name"),
            "Feedback",
            &["Help", "Error"],
            &[false, true],
            5,
            |text, error| {
                let field = Field::new(text).child(Input::new("").focusable(false));
                if error {
                    field.error(Some("Name is required")).into()
                } else {
                    field.help(Text::new("Use a short name")).into()
                }
            },
            |text, error| {
                let feedback = if error {
                    "error(Some(\"Name is required\"))"
                } else {
                    "help(Text::new(\"Use a short name\"))"
                };
                format!(
                    "Field::new({text:?})\n    .child(Input::new(\"\").focusable(false))\n    .{feedback}"
                )
            },
        )
    },
};

pub(super) const TOAST: WidgetMeta = WidgetMeta {
    id: WidgetId::Toast,
    name: "Toast",
    category: "Overlays",
    summary: "Preview a notification inline without starting a timer",
    keywords: "toast alert notification title",
    create: || {
        ChoiceDemo::boxed(
            ("Message", "Changes saved"),
            "Title",
            &["Success", "Notice"],
            &["Success", "Notice"],
            4,
            |text, title| Toast::new(text).title(Some(title)).into(),
            |text, title| format!("Toast::new({text:?}).title(Some({title:?}))"),
        )
    },
};
