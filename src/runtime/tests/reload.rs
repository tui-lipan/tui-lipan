use super::*;
use crate::{VStack, child};

struct Counter<const VERSION: u8> {
    root: bool,
    edited: bool,
}

impl<const VERSION: u8> Component for Counter<VERSION> {
    type Properties = u8;
    type Message = ();
    type State = u8;

    fn create_state(&self, seed: &u8) -> u8 {
        *seed
    }

    fn save_reload_state(&self, ctx: &Context<Self>) -> Option<Vec<u8>> {
        Some(vec![0xff, ctx.state])
    }

    fn restore_reload_state(&mut self, ctx: &mut Context<Self>, bytes: &[u8]) -> bool {
        let [0xff, count] = bytes else {
            return false;
        };
        ctx.state = *count;
        // Reject after a partial write to exercise fallback to fresh props.
        *count != 51
    }

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        ctx.state += 1;
        Update::none()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let count = Text::new(ctx.state.to_string());
        if !self.root {
            return count.into();
        }
        let leaf = |seed| {
            child(
                || Counter::<1> {
                    root: false,
                    edited: false,
                },
                seed,
            )
        };
        let mut stack = VStack::new()
            .child(count)
            // Same local key as the direct child, in another container.
            .child(crate::Memo::new(0).build(move || leaf(80).key("a")));
        if self.edited {
            stack = stack
                .child(leaf(0).key("b"))
                .child(leaf(0).key("a"))
                .child(VStack::new().child(leaf(0).component_state_key("modal")))
                .child(
                    child(
                        || Counter::<2> {
                            root: false,
                            edited: false,
                        },
                        0,
                    )
                    .key("new-type"),
                )
                .child(leaf(0).key("changed-schema"))
                .child(leaf(0));
        } else {
            stack = stack
                .child(leaf(10).key("a"))
                .child(leaf(20).key("b"))
                .child(leaf(30).component_state_key("modal"))
                .child(leaf(40).key("new-type"))
                .child(leaf(50).key("changed-schema"))
                .child(leaf(60))
                .child(leaf(70).key("hidden"));
        }
        stack.into()
    }

    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }
}

fn mount<const VERSION: u8>(handoff: Option<serde_json::Value>) -> RuntimeCore<Counter<VERSION>> {
    let mut runtime = RuntimeCore::new_test(
        Counter {
            root: true,
            edited: handoff.is_some(),
        },
        5,
        Rect::default(),
        Theme::default(),
        SurfaceMode::Fullscreen,
        Rc::new(Cell::new(true)),
    );
    runtime.restore_reload_state(handoff.unwrap_or_default());
    runtime.init();
    runtime
}

fn render<const VERSION: u8>(runtime: &mut RuntimeCore<Counter<VERSION>>) -> Vec<String> {
    runtime.render_element(
        Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 12,
        },
        None,
        None,
        None,
    );
    let mut texts = Vec::new();
    collect_texts(
        runtime.cached_expanded_element.as_ref().unwrap(),
        &mut texts,
    );
    texts
}

#[test]
fn reload_matches_keys_and_types_before_init_and_expires_unused_state() {
    let mut old = mount::<1>(None);
    render(&mut old); // On the next frame the memoized child skips expansion.
    assert_eq!(
        render(&mut old),
        ["6", "81", "11", "21", "31", "41", "51", "61", "71"]
    );
    let state = old.save_reload_state();
    let mut new = mount::<1>(Some(state.clone()));
    // init runs again after restoration. Unkeyed, replaced and incompatible
    // children use the new seed instead.
    assert_eq!(
        render(&mut new),
        ["7", "82", "22", "12", "32", "1", "1", "1"]
    );
    // The memoized leaf, reordered siblings, moved modal and root restored.
    // The removed and retyped children left two unmatched saved payloads.
    let report = &new.components.reload.as_ref().unwrap().report;
    assert_eq!(report.restored, 5);
    assert_eq!(report.unmatched, 2);
    assert_eq!(report.rejected, 1);
    assert_eq!(report.fresh, 2);
    new.component.edited = false;
    assert_eq!(
        render(&mut new).last().unwrap(),
        "71",
        "opening a hidden child later must not replay old state"
    );

    let mut unrelated = mount::<2>(Some(state));
    assert_eq!(
        render(&mut unrelated),
        ["6", "81", "1", "1", "1", "1", "1", "1"]
    );
}
