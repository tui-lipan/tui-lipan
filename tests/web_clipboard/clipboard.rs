//! Run in a browser with wasm-bindgen-test-runner and chromedriver on PATH.
//! See docs/web-backend.md for the command.
#![cfg(all(test, target_arch = "wasm32"))]

use std::cell::RefCell;
use std::rc::Rc;
use tui_lipan::core::event::{KeyMods, MouseButton, MouseEvent, MouseKind};
use tui_lipan::host::{ClipboardSelection, ServiceError, ServiceResult};
use tui_lipan::prelude::*;
use tui_lipan::{Callback, CopyOnSelect, TextEditor, mount_web};
use wasm_bindgen::prelude::*;
use wasm_bindgen_test::*;

wasm_bindgen_test_configure!(run_in_browser);

#[wasm_bindgen(inline_js = "
let finish;
export function installClipboard() {
    Object.defineProperty(navigator, 'clipboard', {
        configurable: true,
        value: { writeText() {
            delete navigator.clipboard;
            return new Promise((resolve, reject) => {
                finish = allowed => allowed ? resolve() :
                    reject(new DOMException('Permission denied', 'NotAllowedError'));
            });
        } }
    });
}
export async function finishWrite(allowed) {
    finish(allowed);
    await Promise.resolve();
}
")]
extern "C" {
    #[wasm_bindgen(js_name = installClipboard)]
    fn install_clipboard();
    #[wasm_bindgen(js_name = finishWrite)]
    async fn finish_write(allowed: bool);
}

struct Editor(Callback<ServiceResult<ClipboardSelection>>);

impl Component for Editor {
    type Properties = ();
    type State = TextEditor;
    type Message = TextAreaEvent;

    fn create_state(&self, _: &()) -> TextEditor {
        TextEditor::new("alpha beta")
    }

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        ctx.set_clipboard_config(ClipboardConfig {
            copy_on_mouse_select: CopyOnSelect::Clipboard,
            enable_osc52: false,
            ..Default::default()
        });
        ctx.clipboard().on_mouse_copy(Some(self.0.clone()));
        Update::none()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        TextArea::bound(&ctx.state)
            .border(false)
            .padding(0)
            .on_change(ctx.link().callback(|event| event))
            .into()
    }

    fn update(&mut self, event: TextAreaEvent, ctx: &mut Context<Self>) -> Update {
        event.apply_to(&mut ctx.state);
        Update::full()
    }
}

async fn mouse_copy(allowed: bool) -> Vec<ServiceResult<ClipboardSelection>> {
    let results = Rc::new(RefCell::new(Vec::new()));
    let replies = results.clone();
    let editor = Editor(Callback::new(move |result| {
        replies.borrow_mut().push(result)
    }));
    let mut app = mount_web(editor, (), JsValue::NULL, 20, 2).unwrap();
    install_clipboard();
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
    assert!(results.borrow().is_empty(), "write still pending");
    finish_write(allowed).await;
    results.take()
}

#[wasm_bindgen_test]
async fn rejected_mouse_copy_never_reports_success() {
    assert!(matches!(
        mouse_copy(false).await.as_slice(),
        [Err(ServiceError::Failed(_))]
    ));
}

#[wasm_bindgen_test]
async fn successful_mouse_copy_waits_for_the_browser() {
    assert_eq!(mouse_copy(true).await, [Ok(ClipboardSelection::Clipboard)]);
}
