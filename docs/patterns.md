# Patterns & Anti-Patterns

## Common Patterns

### 1. View Function Extraction (Mockup → App Workflow)

Extract reusable view functions so the same code works in both mockup previews and real components:

```rust
// View functions take plain data, return Element
fn sidebar(items: &[&str], selected: usize) -> Element {
    Frame::new()
        .title("Nav").border(true).width(Length::Px(28))
        .child(List::new().items(items.iter().map(|s| ListItem::new(*s))).selected(selected))
        .into()
}

// Step 1: preview with zero boilerplate
fn main() -> tui_lipan::Result<()> {
    let items = vec!["Home", "Settings"];
    mockup!("Preview", { sidebar(&items, 0) })
}

// Step 2: reuse in real component - no changes needed
fn view(&self, ctx: &Context<Self>) -> Element {
    sidebar(&ctx.state.items, ctx.state.selected)
}
```

---

### 2. Reusable Panel Shells (Parameterized UI)

When multiple panels share the same chrome but differ in header/footer labels or body,
extract the shared shell into plain Rust helpers. The parameters come from Rust,
while `rsx!` stays focused on composition.

```rust
fn app_panel(title: impl Into<Arc<str>>, child: impl Into<Element>) -> Element {
    Frame::new()
        .title(title)
        .border(true)
        .padding(1)
        .child(child)
        .into()
}

fn stats_panel(title: &str, value: &str) -> Element {
    app_panel(
        title,
        rsx! {
            Text {
                content: value,
            }
        },
    )
}

fn view(&self, _ctx: &Context<Self>) -> Element {
    rsx! {
        HStack {
            stats_panel("CPU", "42%"),
            stats_panel("Memory", "1.2 GB"),
        }
    }
}
```

This is the preferred pattern when:
- the reusable piece is mostly view/chrome
- there is no local state or message handling
- you want to share the same UI between mockups, examples, and real components

If you want a more structured API, wrap the same idea in a small composite widget:

Composite widget recipe:
- define a `#[derive(Clone)]` props/builder struct;
- store child `Element`s where the composite accepts arbitrary content;
- implement `From<MyComposite> for Element`;
- build the returned tree from existing primitives such as `Frame`, `VStack`,
  `HStack`, `Text`, and `Button`.

```rust
#[derive(Clone)]
struct AppPanel {
    title: Arc<str>,
    child: Element,
}

impl AppPanel {
    fn new(title: impl Into<Arc<str>>, child: impl Into<Element>) -> Self {
        Self {
            title: title.into(),
            child: child.into(),
        }
    }
}

impl From<AppPanel> for Element {
    fn from(panel: AppPanel) -> Element {
        Frame::new()
            .title(panel.title)
            .border(true)
            .padding(1)
            .child(panel.child)
            .into()
    }
}
```

Use this when the same shell needs a named, reusable API such as
`AppPanel::new(...)`, `.footer_left(...)`, `.titles(...)`, and `.footer(...)`.

Choose the abstraction level by behavior:
- **Helper function returning `Element`** - best for simple reusable shells
- **Composite widget struct** - best for reusable builder-style UI with several options
- **`Component` with `Properties`** - best when the reusable panel has its own state or events
- **[`CustomWidget`](widgets/custom.md)** lets the application measure and paint a single interactive leaf in cells.

---

### 3. Numbered List Rows

Prefer `ListItem::numbered(...)` or `ListItem::bulleted(...)` instead of embedding
the prefix in the label string yourself. Extra lines automatically indent under the
label text.

```rust
use tui_lipan::ListItemLine;

List::new().items([
    ListItem::new("Alpha")
        .numbered(1)
        .line(ListItemLine::new("first option")),
    ListItem::new("Beta")
        .numbered(2)
        .line(ListItemLine::new("second option")),
])
```

---

### 4. Background Command Pattern

Offload blocking I/O to a background thread:

```rust
fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
    match msg {
        Msg::LoadUser(id) => {
            ctx.state.loading = true;
            let cmd = ctx.link().command(move |link| {
                let user = db::get_user(id);   // blocking
                link.send(Msg::UserLoaded(user));
            });
            Update::render_with_command(cmd)
        }
        Msg::UserLoaded(user) => {
            ctx.state.loading = false;
            ctx.state.user = Some(user);
            Update::render()
        }
    }
}
```

For an interactive subprocess that needs the real TTY, such as `$EDITOR` or a pager,
use `Command::on_ui_thread` with `terminal_handoff`. Call
`ctx.request_full_repaint()` after the subprocess exits if needed. See
[External programs](external-programs.md).

---

### 4. Keyed Coalescing (Filter-as-You-Type)

Avoid stale search results by using `TaskPolicy::LatestOnly`:

```rust
Msg::QueryChanged(q) => {
    ctx.state.query = q.clone();
    let cmd = ctx.link().command_keyed(
        "search",
        TaskPolicy::LatestOnly,
        move |link| {
            let results = search_items(&q);
            link.send(Msg::SearchDone(results));
        },
    );
    Update::render_with_command(cmd)  // Redraw to show query immediately
}
```

---

### 4b. Keyed Async Resource State (`Resource<K, V, E>`)

When a view loads keyed records with caching, refresh-while-visible, explicit retry, invalidation,
and stale-result protection, store a `tui_lipan::Resource<K, V, E>` directly in `Component::State`
instead of hand-rolling loading flags, request counters, and caches:

```rust
let link = ctx.link().clone();
match msg {
    Msg::Select(id) => {
        let client = self.client.clone();
        let cmd = ctx.state.item.load(id, &link, Msg::ItemLoaded, move |id, cancel| {
            if cancel.is_cancelled() {
                return Err("cancelled".to_owned());
            }
            client.fetch(*id)
        });
        Update::render_with_command(cmd)
    }
    Msg::Refresh => {
        let client = self.client.clone();
        let cmd = ctx.state.item.refresh(&link, Msg::ItemLoaded, move |id, cancel| {
            client.fetch(*id)
        });
        Update::render_with_command(cmd)
    }
    Msg::Retry => {
        let client = self.client.clone();
        let cmd = ctx.state.item.retry(&link, Msg::ItemLoaded, move |id, cancel| {
            client.fetch(*id)
        });
        Update::render_with_command(cmd)
    }
    Msg::ItemLoaded(event) => {
        if ctx.state.item.apply(event) {
            Update::render()
        } else {
            Update::none()
        }
    }
}
```

See [Keyed async resources](components.md#keyed-async-resources) and
`examples/async_resource.rs`.

---

### 5. Controlled Scroll with Synced State

For high-frequency scroll callbacks, separate widget-owned runtime state from
visual state. Mirroring the latest offset usually should not rebuild the parent
view.

```rust
// Controlled list with parent-managed offset
List::new()
    .items(self.items.clone())
    .selected(self.selected)
    .on_scroll_to(ctx.link().callback(Msg::Scrolled))

// In update:
Msg::Scrolled(offset) => {
    ctx.state.scroll_offset = offset;
    Update::none()
}
```

For `ScrollView::on_viewport_change`, return `Update::none()` when only the
stored offset changed. Return `Update::render()` only when visible metadata
changes the emitting component's view or subtree, such as a sticky header label.
Reserve `Update::full()` for state that affects other scopes or root-level
composition.

---

### 5a. Read-only list with no selection

Pass `.selected(None)` when a list should show rows without a current-row
highlight (for example a directory preview pane). Keyboard navigation still
adopts the first/last selectable row on Down/Up so the list is not inert.

```rust
List::new()
    .items(preview_entries.iter().map(|e| ListItem::new(e.name.clone())))
    .selected(None)
    .focusable(false)
```

---

### 6. Memoized Heavy Child Components

When a parent rerenders often but some child panels/rows are expensive to rebuild, move those
children into their own `Component` and give them a stable `memo_key()`:

```rust
impl Component for MessageRow {
    type Message = RowMsg;
    type Properties = MessageRowProps;
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn memo_key(&self, props: &Self::Properties, _ctx: &Context<Self>) -> Option<u64> {
        Some(props.revision)
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        render_message_row(ctx.props)
    }

    fn update(&mut self, _msg: RowMsg, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }
}
```

Use this when:
- the subtree is expensive to build
- parent updates are frequent but mostly unrelated to the child
- the child's visual output is driven by a clear semantic revision key

Avoid using `memo_key()` as a manual diff cache for everything. If the subtree is cheap, a plain
view helper is simpler.

---

### 7. Focus Routing

Use stable keys and explicit requests for pane-level navigation. This works under every
`FocusPolicy`, including `Manual`:

```rust
fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
    match msg {
        Msg::FocusSidebar => { ctx.request_focus("sidebar"); Update::none() }
        Msg::FocusEditor  => { ctx.request_focus("editor");  Update::none() }
    }
}

fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
    match key.code {
        KeyCode::Char('1') if key.mods.ctrl => {
            ctx.request_focus("sidebar");
            KeyUpdate::handled(Update::none())
        }
        KeyCode::Char('2') if key.mods.ctrl => {
            ctx.request_focus("editor");
            KeyUpdate::handled(Update::none())
        }
        _ => KeyUpdate::unhandled(Update::none())
    }
}
```

Use `.tab_stop(false)` when a target should remain pointer/programmatically focusable but should
not lengthen the global Tab ring. Wrap editor groups in `FocusScope::Contain` when Tab should cycle
inside the group, and use pane-switch commands to leave it. Use `FocusScope::Exclude` for a subtree
that should be absent from automatic and pointer focus while retaining `request_focus(key)` as an
escape hatch.

Key dynamic focus targets. Under `OnDemand`, a temporarily unmounted focused key is retained and
focus returns when that key remounts. Call `ctx.blur()` to forget it. Stable keys also suppress
spurious widget `on_blur`/`on_focus` pairs across remounts.

Capturing overlays also make app-level focus handoff safe: `ctx.request_focus` may target content
mounted behind a modal without first checking whether a modal is open. The framework keeps the
latest outside target and applies it after the capture closes. Requests for fields inside the modal
still resolve immediately, and `ctx.blur()` explicitly cancels both retained destinations.

#### Arrow Navigation Across a Group of Widgets

Framework traversal is linear: Tab and Shift-Tab walk one ring. Arrow keys belong to the focused
widget — `Tabs` moves its active tab, `List` moves its selection — and only reach the component
when the focused widget ignores them, which is exactly the case for a row of `Button`s. That
bubbling `on_key` is where grid-style navigation lives:

```rust
const ROWS: [&[&str]; 2] = [&["cut", "copy", "paste"], &["undo", "redo"]];

fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
    let Some((row, col)) = ROWS.iter().enumerate().find_map(|(row, keys)| {
        keys.iter()
            .position(|key| ctx.has_focus_within_key(*key))
            .map(|col| (row, col))
    }) else {
        return KeyUpdate::unhandled(Update::none());
    };

    // Rows differ in length, so a vertical move clamps onto the shorter row.
    let in_row = |row: usize, col: usize| ROWS[row][col.min(ROWS[row].len() - 1)];
    let target = match key.code {
        KeyCode::Left => col.checked_sub(1).map(|col| in_row(row, col)),
        KeyCode::Right => (col + 1 < ROWS[row].len()).then(|| in_row(row, col + 1)),
        KeyCode::Up => row.checked_sub(1).map(|row| in_row(row, col)),
        KeyCode::Down => (row + 1 < ROWS.len()).then(|| in_row(row + 1, col)),
        _ => None,
    };

    match target {
        Some(target) => {
            ctx.request_focus(target);
            KeyUpdate::handled(Update::render())
        }
        // Unhandled at the edges, so the key still reaches app and framework bindings.
        None => KeyUpdate::unhandled(Update::none()),
    }
}
```

`examples/widgets.rs` runs this over two button rows. Composite widgets that own a group — `Radio`,
`DatePicker` — already implement the same idea internally as one tab stop plus arrows; follow that
shape when a group is really one control, and keep the group's members out of the Tab ring with
`.tab_stop(false)`.

---

### 8. Conditional Overlay Pattern

Show modals/overlays via state flags (not routing):

```rust
// State
struct State {
    show_delete_confirm: bool,
    selected_item: usize,
}

// View
fn view(&self, ctx: &Context<Self>) -> Element {
    rsx! {
        VStack {
            List { items: ..., selected: ctx.state.selected_item }

            if ctx.state.show_delete_confirm {
                Modal {
                    title: "Confirm Delete",
                    dismiss_on_click_outside: false,
                    on_close: ctx.link().callback(|_| Msg::CancelDelete),
                    VStack {
                        gap: 1,
                        Text { content: "This cannot be undone." }
                        HStack {
                            gap: 1,
                            Button {
                                label: "Cancel",
                                on_click: ctx.link().callback(|_| Msg::CancelDelete),
                            }
                            Button {
                                label: "Delete",
                                on_click: ctx.link().callback(|_| Msg::ConfirmDelete),
                            }
                        }
                    }
                }
            }
        }
    }
}
```

---

### 9. Toast from Update

```rust
Msg::SaveSuccess => {
    ctx.toast().push(Toast::new("File saved!"));
    Update::none()
}
Msg::SaveError(e) => {
    ctx.toast().push(Toast::new(format!("Error: {e}")).title(Some("Error")));
    Update::none()
}
```

---

### 10. Dynamic Tab Management

Keep a unique document ID as the active value across reorder. In the following
view and update fragments, each document has an `ItemId` and a shared title.

```rust
DraggableTabBar::new()
    .focusable(true)
    .tabs(ctx.state.docs.iter().map(|doc| {
        DraggableTab::new(doc.title.clone()).id(doc.id.clone()).closeable(true)
    }))
    .selected_id(ctx.state.active.clone())
    .on_select_id(ctx.link().callback(|ev: tui_lipan::TabIdEvent| Msg::Select(ev.id)))
    .on_close_id(ctx.link().callback(|ev: tui_lipan::TabIdEvent| Msg::Close(ev.id)))
    .on_reorder(ctx.link().callback(Msg::Move))
```

```rust
match msg {
    Msg::Select(id) => ctx.state.active = Some(id),
    Msg::Close(id) => {
        ctx.state.docs.retain(|doc| doc.id != id);
        if ctx.state.active.as_ref() == Some(&id) {
            ctx.state.active = None;
        }
    }
    Msg::Move(event) => {
        let doc = ctx.state.docs.remove(event.from);
        ctx.state.docs.insert(event.to, doc);
    }
}
Update::render()
```

For strips with vacant slots use `event.order`. See [tab events](widgets/tabs.md#events).

---

### 11. Markdown Editor + Live Preview

Use `TextArea` for editing and `DocumentView` for display transforms. Keep the
source in one state field and feed both widgets from the same value.

```rust
HStack::new()
    .gap(1)
    .child(
        TextArea::new(ctx.state.markdown.clone())
            .language("markdown")
            .on_change(ctx.link().callback(|ev| Msg::SetMarkdown(ev.value))),
    )
    .child(
        DocumentView::new(ctx.state.markdown.clone())
            .markdown()          // requires feature "markdown"
            .line_numbers(true)
            .wrap(true),
    )
```

For scroll-sync, emit source-line metrics from editor/preview and set
`DocumentView::scroll_to_source_line(...)`.

### 11a. TextArea inline sentinels (@mentions, file tokens)

Store app data on `TextAreaSentinel::payload(your_type)` and rely on `SentinelId` + `on_sentinel_event` for deletes instead of mirroring index → metadata maps. Use `TextAreaSnapshot::capture` / `apply` for stash–restore. See [`widgets/input.md`](widgets/input.md#custom-inline-sentinels-extmarks).

---

### 12. Choosing the Right Container

| Need | Use | Don't use |
|------|-----|-----------|
| Stack children vertically | `VStack` | `Frame` (unless you need border/labels) |
| Stack children horizontally | `HStack` | `Frame` (unless you need border/labels) |
| Border + header/footer labels | `Frame` | bare VStack with manual border |
| Responsive card columns | [`Grid::auto_fit`](widgets/layout.md#grid) | - |
| Limit a wrapping filter bar | [`Flow::max_rows`](widgets/layout.md#flow) | - |
| Anchor a floating pane | [`Canvas`](widgets/layout.md#canvas) | - |
| Overlay children on top of each other | `ZStack` | - |
| Center a single child | `Center` | VStack with align + justify hacks |
| Scrollable content | `ScrollView` | Use [`lazy_children`](widgets/layout.md#building-rows-on-demand) for long transcripts or `lazy_children_indexed` for frequent jumps by key |
| Resizable split panes | `Splitter` | - |

**`Frame` is for visual chrome, not layout.** Use `Frame` only when you need one or
more of: border, header/footer labels, tab titles, join_frame, clipping, or `EdgeDecoration`.
If you just need to group children, use `VStack` or `HStack` directly.

---

## Anti-Patterns (Common Mistakes)

### ❌ Returning `Update::render()` when nothing changed

```rust
// BAD: triggers unnecessary re-render
Msg::SomeEvent => Update::render()

// GOOD: only redraw if state actually changed
Msg::SomeEvent => {
    if self.process(msg) {
        Update::render()
    } else {
        Update::none()
    }
}
```

This is especially expensive for high-frequency widget callbacks. Avoid full
root rebuilds when callbacks only synchronize runtime metadata:

```rust
// BAD: rebuilds the whole component tree on every wheel/drag event
Msg::ViewportChanged(event) => {
    ctx.state.scroll_offset = event.offset;
    Update::render()
}

// GOOD: the ScrollView already moved; just remember the settled offset
Msg::ViewportChanged(event) => {
    ctx.state.scroll_offset = event.offset;
    Update::none()
}
```

---

### ❌ Missing `.key(...)` on list items or dynamic children

```rust
// BAD: reconciliation uses position - breaks on insert/remove
rsx! {
    VStack {
        for item in &items {
            ItemWidget { data: item.clone() }
        }
    }
}

// GOOD: stable key for each child
rsx! {
    VStack {
        for item in &items {
            ItemWidget { key: item.id.to_string(), data: item.clone() }
        }
    }
}
```

---

### ❌ Blocking the main thread in `update()` or `view()`

```rust
// BAD: blocks the render loop
Msg::LoadData => {
    let data = std::fs::read_to_string("data.json").unwrap();  // BLOCKS
    ctx.state.data = data;
    Update::render()
}

// GOOD: use a command
Msg::LoadData => {
    Update::render_with_command(ctx.link().command(|link| {
        let data = std::fs::read_to_string("data.json").unwrap();
        link.send(Msg::DataLoaded(data));
    }))
}
```

---

### ❌ Using `TaskPolicy::QueueAll` for search/filter

```rust
// BAD: stale results pile up; each keystroke queues a new search
ctx.link().command_keyed("search", TaskPolicy::QueueAll, ...)

// GOOD: drop old pending searches
ctx.link().command_keyed("search", TaskPolicy::LatestOnly, ...)
```

---

### ❌ Forgetting to drain `screen.drain_responses()`

TUI apps like `fzf`, `vim`, and `lazygit` query terminal capabilities. Not forwarding responses causes them to hang or malfunction.

```rust
// BAD: missing response forwarding
screen.process_bytes(&bytes);
let snapshot = screen.render_snapshot();

// GOOD: always drain and forward
screen.process_bytes(&bytes);
if let Some(pty) = &self.pty {
    for response in screen.drain_responses() {
        let _ = pty.write(&response);
    }
}
let snapshot = screen.render_snapshot();
```

---

### Inline resize and cursor position

Let the terminal presenter reserve rows before drawing. Moving the cursor first
changes the anchor it uses to keep an inline viewport in place after reflow.

---

### ❌ Missing `PartialEq` on Properties

Properties must implement `Clone + PartialEq` for reconciliation to work. Without `PartialEq`, props changes may not trigger `on_props_changed`.

```rust
// BAD
#[derive(Clone)]
struct Props { value: String }

// GOOD
#[derive(Clone, PartialEq)]
struct Props { value: String }
```

---

### ❌ Accessing image clipboard without `image` feature

```rust
// BAD: will not compile without feature "image"
use tui_lipan::ImageContent;  // Only available with feature "image"

// Check Cargo.toml: features = ["image"]
```

---

### ❌ Using `Color::named()` for precise contrast

```rust
// BAD: Color::Gray varies between terminal palettes
Button::new("Click").focus_style(Style::new().bg(Color::Gray))

// GOOD: use explicit RGB for predictable contrast behavior
Button::new("Click").focus_style(Style::new().bg(Color::rgb(80, 80, 80)))
```

---

### ❌ Setting default values explicitly

Don't set properties that are already the default - it adds noise and signals misunderstanding of the framework. Common offenders:

```rust
use tui_lipan::CaretShape;

// BAD: explicit framework defaults add noise
Input::new(query.clone())
    .focusable(true)                   // interactive widgets are focusable by default

VStack::new()
    .width(Length::Flex(1))            // containers default to Flex(1)
    .height(Length::Flex(1))           // containers default to Flex(1)
    .align(Align::Start)              // Start is the default
    .justify(Justify::Start)          // Start is the default

App::new()
    .mouse(true)                      // true in fullscreen mode by default
    .contrast_policy(ContrastPolicy::Wcag)  // Wcag is the default

// GOOD: Let the theme provide the shared caret, or explicitly override it when needed
Input::new(query.clone())                    // inherits the active theme caret
Input::new(query.clone())
    .caret_shape(CaretShape::Bar)     // explicit per-input override

VStack::new()
    .align(Align::Center)             // Center is NOT the default - this IS meaningful
```

---

### ❌ Setting background color on every widget and style variant

Background color inherits from the nearest ancestor. Don't repeat it on every child or sub-style:

```rust
// BAD: Repeating bg on every widget and sub-style
Frame::new()
    .style(Style::new().bg(Color::indexed(235)))
    .child(
        Input::new(query.clone())
            .style(Style::new().fg(Color::White).bg(Color::indexed(235)))
            .focus_style(Style::new().fg(Color::White).bg(Color::indexed(235)).bold())
    )
    .child(
        List::new()
            .items(items)
            .selection_style(Style::new().fg(Color::Cyan).bg(Color::indexed(235)))
    )

// GOOD: Set bg once on the parent; children inherit it.
// Only set bg when you want a DIFFERENT background.
Frame::new()
    .style(Style::new().bg(Color::indexed(235)))
    .child(
        Input::new(query.clone())
            .style(Style::new().fg(Color::White))
            .focus_style(Style::new().fg(Color::White).bold())
    )
    .child(
        List::new()
            .items(items)
            .selection_style(Style::new().fg(Color::Cyan).bold())
    )
```

See [`styling.md`](./styling.md) for the full style inheritance rules.

> **Note**: Only `bg` inherits this way. `fg` does **not** inherit - each widget resolves its own foreground color independently.

---

### ❌ Wrapping containers in `Frame` unnecessarily

`Frame` is for visual chrome (border, header/footer labels, clipping). If you just need layout, use `VStack`/`HStack` directly:

```rust
// BAD: Frame adds no value here - no border or labels used
Frame::new()
    .child(
        VStack::new()
            .child(Text::new("Hello"))
            .child(Button::new("Click"))
    )

// GOOD: VStack alone provides the same layout
VStack::new()
    .child(Text::new("Hello"))
    .child(Button::new("Click"))

// GOOD: Frame is justified when you use its features
Frame::new()
    .title("Settings")
    .border(true)
    .footer_right("v1.2")
    .child(
        VStack::new()
            .gap(1)
            .child(Text::new("Hello"))
            .child(Button::new("Click"))
    )
```
