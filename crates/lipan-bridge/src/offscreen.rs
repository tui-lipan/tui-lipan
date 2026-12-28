use std::cell::RefCell;
use std::io;
use std::rc::Rc;

use serde::Deserialize;
use serde_json::{Value, json};
use tui_lipan::KeyBinding;
use tui_lipan::automation::{
    AutomationId, AutomationOptions, AutomationSession, AutomationSnapshot, AutomationStep,
    Selector, SemanticChecked, SemanticRole,
};

use crate::Result;
use crate::cli::{Bridge, Peer};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Size {
    width: u16,
    height: u16,
    #[serde(default)]
    client_version: Option<String>,
}

impl Size {
    fn check(&self) -> Result<()> {
        if !(1..=1024).contains(&self.width) || !(1..=256).contains(&self.height) {
            return Err("expected width 1..1024 and height 1..256".into());
        }
        if let Some(version) = &self.client_version
            && version != env!("CARGO_PKG_VERSION")
        {
            return Err(format!(
                "bridge version mismatch: binary is {}, client is {version}",
                env!("CARGO_PKG_VERSION")
            )
            .into());
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
enum Action {
    Focus { id: String },
    Click { id: String },
    Hover { id: String },
    Key { key: String },
    Type { text: String },
    Resize(Size),
    Close,
}

impl Action {
    fn step(self) -> Result<Option<AutomationStep>> {
        Ok(Some(match self {
            Self::Focus { id } => AutomationStep::focus(Selector::id(AutomationId::try_new(id)?)),
            Self::Click { id } => AutomationStep::click(Selector::id(AutomationId::try_new(id)?)),
            Self::Hover { id } => AutomationStep::hover(Selector::id(AutomationId::try_new(id)?)),
            Self::Key { key } => {
                let binding: KeyBinding = key.parse()?;
                let [event] = binding.key_events()?[..] else {
                    return Err("expected one key".into());
                };
                AutomationStep::key(event)
            }
            Self::Type { text } => AutomationStep::type_text(text),
            Self::Resize(size) => {
                size.check()?;
                AutomationStep::resize(size.width, size.height)
            }
            Self::Close => return Ok(None),
        }))
    }
}

fn frame(snapshot: &AutomationSnapshot) -> Value {
    // Row runs skip the continuation column of wide glyphs, just like ANSI output.
    let mut text = String::new();
    for y in 0..snapshot.frame.height {
        if y > 0 {
            text.push('\n');
        }
        for run in snapshot.frame.row_runs(y) {
            text.push_str(&run.text);
        }
        text.truncate(text.trim_end_matches(' ').len());
    }
    let controls: Vec<_> = snapshot
        .semantics
        .nodes()
        .filter_map(|node| {
            let id = node.automation_id.as_ref()?;
            let role = match node.role {
                SemanticRole::Button => "button",
                SemanticRole::Checkbox => "checkbox",
                SemanticRole::TextBox => "textbox",
                SemanticRole::TextArea => "textarea",
                SemanticRole::SpinButton => "spinbutton",
                SemanticRole::Slider => "slider",
                SemanticRole::TabList => "tablist",
                SemanticRole::ComboBox => "combobox",
                SemanticRole::RadioGroup => "radiogroup",
                _ => return None,
            };
            let enabled = if node.role == SemanticRole::RadioGroup {
                node.children.iter().any(|child| child.enabled)
            } else {
                node.enabled
            };
            let focused = if node.role == SemanticRole::RadioGroup {
                node.focused || node.children.iter().any(|child| child.focused)
            } else {
                node.focused
            };
            let bounds = node.clipped_bounds;
            let mut control = json!({
                "id": id.as_ref(), "role": role, "name": node.name,
                "enabled": enabled, "focused": focused,
                "checked": node.checked.map(|state| state == SemanticChecked::True),
                "invalid": node.invalid,
                "x": bounds.x, "y": bounds.y, "width": bounds.w, "height": bounds.h,
            });
            match node.role {
                SemanticRole::Slider | SemanticRole::SpinButton => {
                    control["value"] = json!(node.range.and_then(|r| r.value));
                }
                SemanticRole::TabList | SemanticRole::RadioGroup => {
                    control["value"] = json!(
                        node.children
                            .iter()
                            .find(|item| item.selected == Some(true))
                            .and_then(|item| item.name.as_deref())
                    );
                }
                SemanticRole::ComboBox => {
                    control["value"] = json!(node.value.as_ref().and_then(|v| v.text.as_deref()));
                    control["expanded"] = json!(node.expanded);
                }
                _ => {}
            }
            Some(control)
        })
        .collect();
    json!({
        "width": snapshot.viewport.w, "height": snapshot.viewport.h,
        "text": text, "ansi": snapshot.frame.to_ansi_text(),
        "controls": controls
    })
}

fn session(peer: &Rc<RefCell<Peer>>) -> Result<()> {
    let size: Size = peer.borrow_mut().read()?;
    size.check()?;
    let options = AutomationOptions::default().viewport(size.width, size.height);
    let mut app = AutomationSession::new(Bridge::mount(peer)?, options)?;
    loop {
        peer.borrow_mut().send(frame(app.snapshot()))?;
        let action: Action = peer.borrow_mut().read()?;
        let Some(step) = action.step()? else {
            return Ok(());
        };
        let result = app.execute(step);
        let mut channel = peer.borrow_mut();
        if let Some(error) = channel.failure.take() {
            return Err(error);
        }
        if channel.stopped {
            return channel.send(json!({"quit": true}));
        }
        result?;
    }
}

pub fn serve() -> Result<()> {
    let peer = Rc::new(RefCell::new(Peer::new(io::stdin(), io::stdout())));
    if let Err(error) = session(&peer) {
        peer.borrow_mut()
            .send(json!({"error": error.to_string()}))?;
    }
    Ok(())
}
