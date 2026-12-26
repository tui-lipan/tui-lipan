use std::sync::Arc;

use wasm_bindgen::prelude::*;

use tui_lipan::WebTerminal;
use tui_lipan::core::component::{Component, Context, KeyUpdate, Update};
use tui_lipan::core::element::Element;
use tui_lipan::core::event::{KeyCode, KeyEvent};
use tui_lipan::mount_web;
use tui_lipan::prelude::{BorderStyle, Frame, Text, VStack};
use tui_lipan::style::Style;
use tui_lipan_web_shared::mouse_event_from_raw;

struct WebCounter;

struct Counter {
    title: Arc<str>,
    label: Arc<str>,
    count: i32,
    step: i32,
    border: BorderStyle,
}

impl Component for WebCounter {
    type Message = Counter;
    type Properties = ();
    type State = Counter;

    fn create_state(&self, _props: &Self::Properties) -> Self::State {
        Counter {
            title: "wasm hello".into(),
            label: "count".into(),
            count: 0,
            step: 1,
            border: BorderStyle::Plain,
        }
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let state = &ctx.state;
        Frame::new()
            .title(state.title.clone())
            .border_style(state.border)
            .child(
                VStack::new()
                    .gap(1)
                    .child(
                        Text::new(format!("{}: {}", state.label, state.count))
                            .style(Style::new().bold()),
                    )
                    .child(Text::new(format!("+ / -   step {}", state.step))),
            )
            .into()
    }

    fn update(&mut self, settings: Counter, ctx: &mut Context<Self>) -> Update {
        ctx.state = settings;
        Update::render()
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        match key.code {
            KeyCode::Char('+') | KeyCode::Char('=') => {
                ctx.state.count = ctx.state.count.saturating_add(ctx.state.step);
                KeyUpdate::handled(Update::render())
            }
            KeyCode::Char('-') | KeyCode::Char('_') => {
                ctx.state.count = ctx.state.count.saturating_sub(ctx.state.step);
                KeyUpdate::handled(Update::render())
            }
            _ => KeyUpdate::unhandled(Update::none()),
        }
    }
}

#[wasm_bindgen]
pub struct WebHelloHandle {
    app: std::cell::RefCell<WebTerminal<WebCounter>>,
}

#[wasm_bindgen]
impl WebHelloHandle {
    #[wasm_bindgen(constructor)]
    pub fn new(term: JsValue, cols: u16, rows: u16) -> Result<WebHelloHandle, JsValue> {
        let app = mount_web(WebCounter, (), term, cols, rows).map_err(js_err)?;
        Ok(Self {
            app: std::cell::RefCell::new(app),
        })
    }

    pub fn configure(
        &self,
        title: String,
        label: String,
        count: i32,
        step: i32,
        border: &str,
    ) -> Result<(), JsValue> {
        let border = match border {
            "Rounded" => BorderStyle::Rounded,
            "Double" => BorderStyle::Double,
            "Thick" => BorderStyle::Thick,
            _ => BorderStyle::Plain,
        };
        self.app
            .borrow_mut()
            .dispatch_message(Counter {
                title: title.into(),
                label: label.into(),
                count,
                step,
                border,
            })
            .map_err(js_err)
    }

    pub fn on_key_down(&self, ev: web_sys::KeyboardEvent) -> Result<(), JsValue> {
        let Ok(mut app) = self.app.try_borrow_mut() else {
            return Ok(());
        };
        let handled = app.dispatch_key_event(&ev).map_err(js_err)?;
        if handled {
            ev.prevent_default();
        }
        Ok(())
    }

    pub fn resize(&self, cols: u16, rows: u16) -> Result<(), JsValue> {
        self.app
            .borrow_mut()
            .set_viewport(cols, rows)
            .map_err(js_err)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "The shared xterm bridge passes raw SGR fields"
    )]
    pub fn on_mouse(
        &self,
        x: i32,
        y: i32,
        button: u8,
        phase: u8,
        is_wheel: bool,
        shift: bool,
        alt: bool,
        ctrl: bool,
    ) -> Result<(), JsValue> {
        let Some(event) = mouse_event_from_raw(x, y, button, phase, is_wheel, shift, alt, ctrl)
        else {
            return Ok(());
        };

        let Ok(mut app) = self.app.try_borrow_mut() else {
            return Ok(());
        };

        app.dispatch_mouse_event(event).map_err(js_err)
    }

    pub fn prime_clipboard_text(&self, text: String) {
        if let Ok(mut app) = self.app.try_borrow_mut() {
            app.prime_clipboard_text(text);
        }
    }
}

fn js_err(e: impl std::fmt::Display) -> JsValue {
    JsValue::from_str(&e.to_string())
}
