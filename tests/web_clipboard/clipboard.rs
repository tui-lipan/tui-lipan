//! Run in a browser with wasm-bindgen-test-runner and chromedriver on PATH.
//! See docs/web-backend.md for the command.
#![cfg(all(test, target_arch = "wasm32"))]

use tui_lipan::core::event::{KeyMods, MouseButton, MouseEvent, MouseKind};
use tui_lipan::host::{ClipboardSelection, ServiceError, ServiceResult};
use tui_lipan::prelude::*;
use tui_lipan::{CopyOnSelect, TextEditor, WebTerminal, mount_web};
use wasm_bindgen::prelude::*;
use wasm_bindgen_test::*;

wasm_bindgen_test_configure!(run_in_browser);

#[wasm_bindgen(inline_js = "
export function terminal() {
    return { output: '', write(data) { this.output += data; } };
}
export function takeOutput(term) {
    const output = term.output;
    term.output = '';
    return output;
}
export function installClipboard(term) {
    Object.defineProperty(navigator, 'clipboard', {
        configurable: true,
        value: { writeText() {
            delete navigator.clipboard;
            return new Promise((resolve, reject) => {
                term.finish = allowed => allowed ? resolve() :
                    reject(new DOMException('Permission denied', 'NotAllowedError'));
            });
        } }
    });
}
export function nextFrame() {
    return new Promise(requestAnimationFrame);
}
export function finishWrite(term, allowed) {
    term.finish(allowed);
    return nextFrame();
}
")]
extern "C" {
    fn terminal() -> JsValue;
    #[wasm_bindgen(js_name = takeOutput)]
    fn take_output(term: &JsValue) -> String;
    #[wasm_bindgen(js_name = installClipboard)]
    fn install_clipboard(term: &JsValue);
    #[wasm_bindgen(js_name = nextFrame)]
    async fn next_frame();
    #[wasm_bindgen(js_name = finishWrite)]
    async fn finish_write(term: &JsValue, allowed: bool);
}

struct Editor;

enum Message {
    Edit(TextAreaEvent),
    Copied(ServiceResult<ClipboardSelection>),
}

impl Component for Editor {
    type Properties = ();
    type State = (TextEditor, Vec<ServiceResult<ClipboardSelection>>);
    type Message = Message;

    fn create_state(&self, _: &()) -> Self::State {
        (TextEditor::new("alpha beta"), Vec::new())
    }

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        ctx.set_clipboard_config(ClipboardConfig {
            copy_on_mouse_select: CopyOnSelect::Clipboard,
            enable_osc52: false,
            ..Default::default()
        });
        ctx.clipboard()
            .on_mouse_copy(Some(ctx.link().callback(Message::Copied)));
        Update::none()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        match ctx.state.1.as_slice() {
            [] => (),
            [Ok(ClipboardSelection::Clipboard)] => return Text::new("COPIED").into(),
            [Err(ServiceError::Failed(_))] => return Text::new("DENIED").into(),
            other => panic!("unexpected copy results: {other:?}"),
        }
        TextArea::bound(&ctx.state.0)
            .border(false)
            .padding(0)
            .on_change(ctx.link().callback(Message::Edit))
            .into()
    }

    fn update(&mut self, message: Message, ctx: &mut Context<Self>) -> Update {
        match message {
            Message::Edit(event) => {
                event.apply_to(&mut ctx.state.0);
            }
            Message::Copied(result) => ctx.state.1.push(result),
        }
        Update::full()
    }
}

async fn start_copy(term: &JsValue) -> WebTerminal<Editor> {
    let mut app = mount_web(Editor, (), term.clone(), 20, 2).unwrap();
    install_clipboard(term);
    for (x, kind) in [
        (0, MouseKind::Down(MouseButton::Left)),
        (5, MouseKind::Drag(MouseButton::Left)),
        (5, MouseKind::Up(MouseButton::Left)),
    ] {
        app.dispatch_mouse_event(MouseEvent {
            x,
            y: 0,
            kind,
            mods: KeyMods::NONE,
        })
        .unwrap();
    }
    // Let mounting and input finish while the clipboard promise is still pending.
    next_frame().await;
    let pending = take_output(term);
    assert!(
        !pending.contains("COPIED") && !pending.contains("DENIED"),
        "{pending:?}"
    );
    app
}

#[wasm_bindgen_test]
async fn rejected_mouse_copy_renders_failure_without_more_input() {
    let term = terminal();
    let _app = start_copy(&term).await;
    finish_write(&term, false).await;
    let output = take_output(&term);
    assert!(
        output.contains("DENIED") && !output.contains("COPIED"),
        "{output:?}"
    );
}

#[wasm_bindgen_test]
async fn successful_mouse_copy_renders_confirmation_without_more_input() {
    let term = terminal();
    let _app = start_copy(&term).await;
    let other = terminal();
    let _other_app = start_copy(&other).await;
    finish_write(&term, true).await;
    assert!(take_output(&other).is_empty());
    let output = take_output(&term);
    assert!(output.contains("COPIED"), "{output:?}");
    finish_write(&other, false).await;
    assert!(take_output(&other).contains("DENIED"));
    assert!(take_output(&term).is_empty());
}

#[wasm_bindgen_test]
async fn a_late_reply_cannot_repaint_a_dropped_terminal() {
    let term = terminal();
    drop(start_copy(&term).await);
    finish_write(&term, true).await;
    assert!(take_output(&term).is_empty());
}
