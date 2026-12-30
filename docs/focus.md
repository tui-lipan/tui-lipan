# Focus

Focus controls keyboard routing, traversal, pointer focus, focus scopes, and focus-change
notifications. Configurable bindings and chords are documented in
[`keybindings.md`](keybindings.md).

## Focus visibility

With the default `FocusVisibility::Auto`, pressing a button, checkbox, tab or
similar control hides its keyboard highlight even if it already had focus.
The next key press, text input or paste restores the highlight and still
reaches the app. Moving focus also restores it, so a dialog opened by a click
shows its default button immediately.

Editors, lists, calendar grids and pane borders keep their focus cues.
Use `ctx.has_focus_within()` or `ctx.has_focus_within_key(key)` for active panes
and selection. For a control's highlight use `ctx.has_visible_focus_within()`
or `ctx.has_visible_focus_within_key(key)`. Both pairs update together.

To keep the previous highlight and [hover](events.md#pointer-hover-and-typing)
behavior, import `tui_lipan::FocusVisibility` and use
`App::new().focus_visibility(FocusVisibility::Always).dismiss_hover_on_key(false)`.

## Host Window Focus

Any mounted component can observe host window focus through
`on_window_focus_changed(focused, ctx)`. Widget focus determines which widget receives
keyboard input and can change through traversal or `ctx.request_focus`. A child `Terminal`
that enables CSI `?1004` receives its own focus sequences from the runner.

Losing host-window focus clears pointer hover: widget hover styles, `MouseRegion`
`on_hover_change(false)`, toast hover pauses, and modifier-held terminal link hover. Terminals do
not report the pointer leaving the window while it stays focused, so hover can remain until the next
mouse event or a focus-out. An inline viewport also clears hover when a mouse report falls outside
that viewport.

## Focus Policy

Configure framework-initiated focus movement on `App`:

```rust
App::new()
    .focus_policy(FocusPolicy::OnDemand)
    .mount(Root)
```

| Policy | Startup and fallback | Tab and pointer focus | Explicit APIs |
|--------|----------------------|-----------------------|---------------|
| `OnDemand` | Starts unfocused; restores stable keyed targets but has no first-widget fallback. This is the default. | Enabled | Enabled |
| `Auto` | Focuses the first eligible widget at startup and when no prior target can be restored. | Enabled | Enabled |
| `Manual` | Starts unfocused; restores only an exact keyed target and never uses tag or first-widget fallback. | Global traversal and click-to-focus disabled | Enabled |

`Manual` disables framework-initiated movement, not focus itself. Calls to
`ctx.request_focus`, `ctx.focus_next`, and `ctx.focus_prev` still work. Capturing overlays are
the other deliberate exception: they auto-focus and trap by default even under `Manual`.

## Focus Acquisition Controls

These properties answer independent questions:

| Property | Meaning |
|----------|---------|
| `focusable` | The widget may own focus and receive focused keyboard input. |
| `tab_stop` | The widget participates in next/previous traversal. Default: `true`. |
| `pointer_focus` | Pointer presses may acquire focus from the element or its descendants. Default: `true`. |

A left-button press focuses the pressed widget when it is focusable. Otherwise it focuses the
pressed widget's first focusable descendant, and failing that its nearest focusable ancestor. For
example, clicking a `MouseRegion` row inside a `.focusable(true)` `ScrollView` focuses the
`ScrollView`. Splitter handle presses preserve the current keyboard focus throughout a resize;
clicking content inside a splitter still follows the normal pointer focus rules.

A widget with `.focusable(true).tab_stop(false)` is omitted from Tab traversal but remains
reachable by pointer focus and `ctx.request_focus(key)`. A non-focusable widget cannot become a
focus target. An element subtree with `.pointer_focus(false)` keeps hit testing and pointer
callbacks, Tab traversal, and explicit `request_focus` behavior. Both this setting and
`FocusScope::Exclude` let users click and drag to select text or bytes without moving keyboard focus.

Incidental controls such as `Accordion`, `DraggableTabBar`, `DragSource`, `Hyperlink`, `PanView`,
`Splitter`, and `Tabs` are not focusable by default; opt in when their keyboard behavior belongs in the app's focus
ring. Input, editor, and primary data surfaces remain focusable by default.

A [splitter](widgets/layout.md#splitter) uses one stop for all its handles.
A [keyboard drag](widgets/input.md#dragsource) keeps focus on its source,
with destinations chosen using arrows. Tab cancels and proceeds to the
next stop. When moving a keyed item across parents, request focus on its
key after updating the model. [Toast actions](widgets/overlays.md#toast-notifications)
never add stops or steal focus.

### Disabled Widgets

For a disabled option inside a choice widget, the group can still receive
focus. Radio uses the first enabled option as its tab stop when the checked
one is disabled. Assign distinct `focus_key` values to repeated groups.

`.disabled(true)` removes a widget from focus entirely: it is not a tab stop, click-to-focus
skips it, and `ctx.request_focus(key)` will not land on it. A disabled widget refuses every key,
so holding focus would strand keyboard users on a dead stop. Disabling the currently focused
widget releases focus on the next render, and `FocusPolicy::Auto` moves on to the next stop.

Do not add `.tab_stop(false)` alongside `.disabled(true)` — the rule is applied centrally in
`Node::is_focusable`, for every widget that has a `disabled` flag.

```rust
Input::new(value)
    .key("search")
    .tab_stop(false)
```

## Traversal

The default framework bindings are:

| Input | Action |
|-------|--------|
| `Tab` | Move to the next tab stop |
| `Shift+Tab` | Move to the previous tab stop |
| Pointer press | Focus the eligible target before dispatching its interaction |

Tab stops are visited in tree order: a depth-first walk of the element tree as rendered, so
reordering keyed children reorders traversal with them. With no current focus, next traversal
selects the first tab stop and previous traversal selects the last. `Manual` leaves global Tab/Shift+Tab unhandled so widget, command, or component layers
can use those keys. A `TextArea` may consume Tab for insertion or block indentation
before traversal. With the Code preset, Shift+Tab outdents when possible
and falls through to traversal otherwise. Provide a shortcut to another
focus target in multi-panel editors. See [Tab behavior](text-editing.md#textarea-tab-behavior).

A `BackTab` event means `Shift+Tab` and retains any other modifiers. For example,
`Ctrl+Shift+Tab` is distinct from the default previous-stop shortcut.

Remap or unbind `focus_next` and `focus_prev` in `keymap.conf`; see
[`keybindings.md`](keybindings.md).

For a narrow navigation row, the [breadcrumb menu](widgets/feedback.md#breadcrumb)
adds a Tab stop in place of hidden ancestors. Escape returns to the trigger.
The [page jump field](widgets/feedback.md#paginationbar) follows the navigation
buttons. A [command button](widgets/input.md#button) skips traversal while its
command is missing or disabled. A priority-based [status bar](widgets/feedback.md#statusbar)
omits controls that no longer fit.

## Unique Focusable Keys

Focus restore matches by key with a tree-wide first hit. Two focusable nodes that
share a key therefore teleport focus silently. Debug builds assert unique
focusable keys after reconcile; colliding non-focusable keys (reconcile siblings)
are allowed. `SegmentedControl` uses one key per mounted instance, independent
of its options. `Radio` hashes labels and `DatePicker` uses `title`. Set an
explicit `.focus_key(...)` when these defaults could collide.

## Programmatic Focus

Focus APIs are available from `update()` and `on_key()`:

```rust
fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
    match msg {
        Msg::Edit(id) => {
            ctx.state.editing = Some(id);
            ctx.request_focus(format!("editor-{id}"));
        }
        Msg::NextPane => ctx.focus_next(),
        Msg::PreviousPane => ctx.focus_prev(),
        Msg::CloseEditor => {
            ctx.state.editing = None;
            ctx.blur();
        }
    }
    Update::render()
}
```

`request_focus(key)` may be issued before the keyed widget mounts; the pending key resolves after
reconciliation. It is also the explicit escape hatch into `FocusScope::Exclude`. While a capturing
overlay is active, a request that resolves outside it is retained instead of moving focus through
the trap. The latest outside request is applied after the last capturing overlay closes. A request
that resolves inside the overlay takes effect immediately without erasing that post-overlay target.
While the capture is active, unresolved keys remain unclassified until a later reconciliation
locates them. Without a capture, normal focus movement replaces an unresolved pending key.

For [lazy ScrollView rows](widgets/layout.md#building-rows-on-demand), request
the row's key and return `Update::render()` so the row can be built and revealed.
Tab visits mounted controls. To focus a specific nested control, reveal its row
first, then request the nested key once the row is mounted.

Keying a **composite** widget keys its container, which is usually not focusable. `request_focus`
on such a key falls back to the container's first focusable descendant — which works until the
composite grows another focusable widget, at which point focus silently lands somewhere else.
Prefer a setter that keys the inner widget directly when one exists, such as
`SearchPalette::input_key`:

```rust
SearchPalette::<T>::new().input_key("command-query")
// ...
ctx.request_focus("command-query");
```

`blur()` clears the current focus, retained focus identity, and any unclassified or deferred focus
request. Under `OnDemand` and `Manual`, the app remains unfocused until focus is established again.
Under `Auto`, the next reconciliation restores the default eligible target, so blur acts as a reset
to automatic focus.

`TestBackend::focus_next()`, `focus_prev()`, `blur()`, and `focused_key()` expose the same behavior
for headless tests. `TestBackend::focus_key(&key)` resolves a key like `ctx.request_focus(key)`,
including a keyed container's first focusable descendant, and `has_focus_within_key(key)` checks
focus inside composite widgets such as `Select`, whose focused trigger carries no key of its own.

## OnDemand Retention And Remounts

`OnDemand` permits no current focus while retaining the key of a focused widget that temporarily
unmounts. If a widget with that key remounts, focus returns to it. This is continuity, not a
first-widget fallback. Use `ctx.blur()` when the old target must be forgotten permanently.

Stable keys are therefore important for dynamic focus targets:

```rust
if let Some(id) = ctx.state.editing {
    Input::new(ctx.state.value.clone()).key(format!("editor-{id}"))
} else {
    Element::empty()
}
```

When no keyed target can be restored, `OnDemand` may restore a surviving target of the same tag
within the reconciled tree, then otherwise remains unfocused. `Manual` skips that tag heuristic so
it cannot move focus to a different same-type widget.

## Focus Scopes

`VStack`, `HStack`, and `Frame` accept `.focus_scope(...)`:

| Scope | Behavior |
|-------|----------|
| `FocusScope::None` | Normal inherited behavior. Default. |
| `FocusScope::Exclude` | Removes the subtree from traversal, automatic fallback, descendant focus, and click-to-focus. Explicit keyed requests may enter it. |
| `FocusScope::Contain` | While focus is inside, next/previous traversal wraps within the nearest containing ancestor. The pane is also opaque from outside: Tab never enters it. |

```rust
use tui_lipan::FocusScope;

HStack::new()
    .child(
        Frame::new()
            .focus_scope(FocusScope::Contain)
            .child(editor_pane),
    )
    .child(
        Frame::new()
            .focus_scope(FocusScope::Exclude)
            .child(read_only_preview),
    )
```

`Contain` is a pane trap, and the trap works in both directions: Tab from outside the pane will
not enter it, just as Tab from inside will not leave. A ring that could Tab *in* but not back
*out* would strand focus, so entering is deliberate — click the pane, `request_focus` a widget
in it, or bind an app-owned pane-switch key:

```rust
use tui_lipan::FocusScope;

// Tab cycles within whichever pane holds focus; F6 moves between panes.
Frame::new().focus_scope(FocusScope::Contain).child(sidebar)
```

The same rule applies to nested panes: an inner `Contain` is not part of its parent's ring.

The pane's *boundary node* is the exception: a `Contain` frame that is itself focusable
(`.focusable(true)`) is a tab stop in the enclosing ring, so keyboard users can still reach the
pane. Tab lands on the frame and the next Tab continues the outer ring; it still never descends
into the contents. The boundary is never a member of its own pane's ring, so cycling inside the
pane cannot leak out over it.

One exception keeps traversal from ever being dead. If *every* tab stop in the tree lives inside
a pane — an app that is a single `Contain` frame, say — Tab from an unfocused app descends into
panes to establish focus. Once focus is inside, that pane's own ring takes over.

Capturing overlay traps take priority over contained scopes: while a capturing overlay is on
top, Tab cycles the overlay's own ring, and panes inside the overlay are opaque to it in the
usual way. The safety valve applies there too - if every tab stop in the overlay lives inside a
pane, the overlay ring descends through panes so the overlay is never a keyboard dead end.

> **Note:** the tab ring is built from tab stops, but focus is granted to anything focusable. A
> widget with `.tab_stop(false)`, or one reached through an `Exclude`/`Contain` escape hatch, is
> focusable without being in the ring. Tab from such a widget moves to the neighbour it *would*
> have had, rather than restarting the ring.

## Focus Groups

Attach `.focus_group(FocusGroup::horizontal())` or `.focus_group(FocusGroup::vertical())` as a
last-in-chain element modifier on any container to enable arrow-key, `Home`/`End`, and optional
type-to-search navigation across its focusable descendants:

```rust
HStack::new()
    .child(rail.focus_group(FocusGroup::vertical().current_key(active_provider)))
    .child(search_palette)
    .child(levels.focus_group(FocusGroup::vertical()))
    .focus_group(
        FocusGroup::horizontal()
            .wrap(false)
            .remember(true)
            .single_tab_stop(true)
            .search_key("model-search"),
    )
```

- **Items**: focusable, enabled, visible descendants in tree order through nested containers and
  components, including `.tab_stop(false)` members. A nested `FocusGroup` counts as one item of
  its parent. `FocusScope::Exclude` subtrees are skipped and `FocusScope::Contain` subtrees are
  opaque.
- **Entry**: entering a group via `Tab`, `Shift+Tab`, or arrows from a sibling lands on
  `current_key`, else the last focused item (matched by key when keyed, if `remember(true)`), else
  the first enabled item. Nested groups resolve recursively. Each mounted group remembers its
  own item. A keyed group can also recover a recent item when remounted under the same parent.
  Use `.remember(false)` to clear and disable that memory.
- **Tab ring**: with the default `single_tab_stop(true)`, only the outermost group is a Tab stop
  so `Tab` leaves the whole group tree. Pass `.single_tab_stop(false)` to keep every member in the
  Tab ring (such as dialog buttons).
- **Keys**: groups handle unmodified arrows along their axis plus `Home` and `End` in tree order
  interleaved with component `on_key` handlers (a component inside a group sees keys before the
  group; one around it sees them after). Other-axis arrows and non-wrapping edge arrows continue
  up; `Home`/`End` stay on the nearest group. When a text editor (`Input`, `TextArea`, or a
  `SearchPalette` search field) has focus, a group moves away only while its text is empty and
  never on `Home`/`End`. Moving focus reveals the target in every surrounding `ScrollView` without
  activating anything. Automatic focus and overlay entry also reveal the item before painting.
- **Scrolling** — When the axes match, arrows and extra movement keys look for a control on
  screen or up to one viewport beyond the visible edge in that direction. If none is close,
  the `ScrollView` scrolls one step and focus stays put. Once focus is offscreen, navigation
  resumes from the visible rows and Enter cannot press a hidden button. Focused text editors
  and terminals keep receiving keys while offscreen. Wrapping starts
  only at a content boundary and leaves the view in place if the opposite page has no control.
  `Home` and `End` look only on the first or last page and scroll there even if it has no control.
  For [lazy rows](widgets/layout.md#building-rows-on-demand), give `current_key` the key
  returned by the row key function.
- Add `h` and `l` alongside the arrows with
  `.previous_keys(KeyCode::Char('h').into()).next_keys(KeyCode::Char('l').into())`.
  Mouse and multi-step bindings never match. Printable keys stay with the editor while typing.
- **Movement events** — `.on_move(Callback<Key>)` runs after each navigation key move,
  including wrapping and moves that mount a row before focusing it. Only the group that moved focus reports the destination's key. Entering
  a nested group reports that group's own key. Unkeyed items, unchanged focus, Tab, pointer
  input, focus requests, restoration and type-to-search emit nothing.
- **Type-to-search**: with `.search_key(key)` set on the nearest group, printable text and paste
  the focused widget declined focus that input, move the caret to the end, and append there.

## Capturing Overlays

Root `Modal` and `Popover` overlays capture and trap focus. Their default `.auto_focus(true)`
focuses the first eligible descendant under every policy, including `Manual`. Dismissal restores
the prior focus entry; opening over an unfocused `OnDemand` app and dismissing returns to no focus.
Closing a controlled overlay by rendering it closed (`Popover::open(false)`, a `Select` picking an
option) counts as dismissal and restores the same entry. Explicit focus operations from that
same update run after restoration: `blur()` clears focus, `focus_next()` and `focus_prev()`
traverse from the restored target, and `request_focus(key)` selects the requested destination.
Programmatic focus requests cannot escape the trap: one latest outside destination is deferred
until dismissal. Nested overlays reclassify it against the remaining parent capture, so a target in
that parent can receive focus as soon as the child closes.

Set `.auto_focus(false)` to retain keyboard capture and trapping while suspending focus inside the
overlay. Empty capturing overlays use the same suspension behavior. Local overlays do not provide
root capture semantics.

Set `Popover::capture_focus(false)` for a passive root-portal overlay that must remain above the
normal tree without taking focus from its trigger, such as autocomplete suggestions. In this mode,
`auto_focus` has no effect, keyboard input continues to route to the existing focused widget, and
explicit focus requests are applied normally rather than deferred.

`ComboBox` uses this mode to keep its query editable while results are visible.
The results accept pointer input and stay out of Tab traversal. Use the input’s
`on_key` to override [dropdown navigation](keybindings.md#dropdown-navigation).

To edit a table cell, anchor a capturing popover with
`Popover::anchor_table_cursor(true)`. The [table grid example](../examples/table_grid.rs)
requests focus by key for its editor and returns focus to the table after
save, Escape or anchor dismissal.

## Widget Focus Controls

`Accordion`, `Button`, `Checkbox`, `CustomWidget`, `DocumentView`, `DragSource`, `DraggableTabBar`, `FileTree`, `Flowchart`, `HexArea`, `Hyperlink`, `Input`, `KeyCapture`, `List`, `ManagedTerminal`, `PanView`, `SearchPalette`, `SequenceDiagram`, `Slider`, `Splitter`, `StateDiagram`, `Table`,
`Tabs`, `Terminal`, `TextArea`, and `Tree` expose `tab_stop`, `on_focus`, and `on_blur`.
`ScrollView` exposes `tab_stop` for focusable scrolling surfaces. Every element supports the
last-in-chain `.pointer_focus(...)` and `.focus_group(...)` controls.
A [custom leaf](widgets/custom.md) becomes focusable with `on_key` unless `focusable` overrides it.
`DatePicker` and `Radio` also expose them, but use roving focus: only the selected day /
active option is a tab stop (see [`widgets/input.md`](widgets/input.md)).

## Focus Events

The focusable widgets listed in [Widget Focus Controls](#widget-focus-controls) expose
`.on_focus(Callback<()>)` and `.on_blur(Callback<()>)` for behavior local to one widget.

Every mounted component can react to widget focus changes in `on_focus_changed`.

```rust
use tui_lipan::FocusChanged;

fn on_focus_changed(&mut self, change: &FocusChanged, ctx: &mut Context<Self>) -> Update {
    let in_editor = change
        .new
        .as_ref()
        .is_some_and(|entry| entry.is_within_key("editor"));
    if ctx.state.editor_focused == in_editor {
        return Update::none();
    }
    ctx.state.editor_focused = in_editor;
    Update::render()
}
```

`FocusChanged` contains optional `old` and `new` `FocusEntry` values. Each entry carries the
focused widget's optional `Key`, public `Tag`, and keyed ancestry. `entry.keys()` iterates keys from
the focused leaf toward the root, including the leaf key when present.
`entry.is_within_key(key)` checks the whole path without depending on its storage. The old entry
keeps its captured path even when its node has already unmounted.

The runtime treats the same node ID, or the same non-empty leaf key after a remount, as one leaf
identity:

- Same leaf identity and the same keyed ancestry emits nothing.
- Same leaf identity under different keyed ancestry emits the app-level `FocusChanged`, but no
  widget blur/focus pair.
- A different leaf identity emits `on_blur(old)`, then `on_focus(new)`, and the app-level change.

This lets a keyed input move between keyed regions without manufacturing a widget blur/focus pair,
while components can still observe that focus entered a different region. An unkeyed focusable
widget replaced during reconciliation may emit a blur/focus pair. Key dynamic focusables when
stable widget callback identity matters.

If an entire editor moves between panes, give its component a
[`component_state_key`](components.md#component-state-keys). When the editor's
live subtree moves with it, even an unkeyed input can keep its focus and
selection. The new pane's focus scopes and capture rules still apply.

The runtime emits widget blur and focus callbacks first, then invokes the component hooks in
tree order, parents before children. Link-backed widget callbacks enqueue messages for the next
pump. A hook can also call `ctx.link().send(msg)` to queue a message after those callbacks.

## Focus Decoration

Focus ownership and focus visuals are independent. Disable all theme-sourced focus decoration
without changing traversal or keyboard routing:

```rust
let theme = Theme::one_dark().focus_decoration(false);
```

Focus style precedence is:

1. Explicit widget `.focus_style(...)`, focused-content style, or scrollbar focus style.
2. `Theme::focus_decoration(false)`, which suppresses inherited/extended theme focus roles,
   per-widget focus palettes, automatic frame focus decoration, and `scrollbar.thumb_focus`.
3. `theme.focus` and widget focus palettes when decoration is enabled.

An explicit style always survives the theme switch. `Theme::focus(Style::default())` only empties
the generic focus role; `focus_decoration(false)` is the complete theme-level kill switch.

Selection styling is not focus decoration. `UnfocusedSelection` and text selections remain
visible when focus decoration is disabled. Because `OnDemand` starts unfocused, a list with a
selected row initially renders its unfocused-selection styling.

## Focus Queries

Use subtree queries to drive app-owned chrome:

```rust
let sidebar_active = ctx.has_focus_within_key("sidebar");

Frame::new()
    .key("sidebar")
    .border_style(if sidebar_active {
        BorderStyle::Thick
    } else {
        BorderStyle::Rounded
    })
    .child(sidebar)
```

In `view`, these report the focus the frame shows. When the frame moves focus after views run,
for a `ctx.request_focus` call, a removed focused widget or an overlay, the views that asked are
rebuilt in the same frame. In `on_key`, they report the current focus, so a key that arrives right
after Tab or a click, before the next render, is routed by where focus is now.

## Keyboard Bubbling

Keyboard input normally starts at the focused widget, then bubbles through the component that
owns it and its parent component scopes to the root `Component::on_key`. A focused widget that the
root component renders directly bubbles straight to the root; nested components are not asked
first. Only when focus cannot be resolved to a mounted widget does bubbling start at the deepest
mounted component scope and continue toward the root. Unhandled keys then continue through app
commands, framework actions, and ambient page-scroll fallback according to `KeyDispatchPolicy`.

In `on_key`, choose whether to consume the key and [what to refresh](components.md#the-update-return-type)
independently. `KeyUpdate::handled(Update::none())` stops bubbling without requesting a frame.
`KeyUpdate::unhandled(Update::render())` refreshes the component and lets its parent process
the same key. If a parent also requests a refresh, the runtime combines the work for that frame.

Under the default `KeyDispatchPolicy::WidgetFirst`, non-terminal dispatch is:

1. Pending app command chord.
2. `TextArea` Tab/Shift+Tab insertion opportunity.
3. Focused widget.
4. Bubbling component `on_key` handlers.
5. App command shortcuts. A key the widget and handlers declined may also start a command chord
   here, so a leader such as `Ctrl+X` works while an editor has focus as long as the editor does
   not use the key itself.
6. Framework actions such as overlay dismissal and focus traversal.
7. The caret of a focused [read-only `TextArea`](widgets/input.md#read-only-text).
8. A single opted-in ambient `ScrollView` for PageUp/PageDown.

The caret moves at step 3 instead for a key that a `ScrollView` or `PanView` around the text
would take there.

`KeyDispatchPolicy::AppCommandsFirst` moves command and framework actions before widget and
bubbling dispatch. Embedded terminals use `TerminalKeyPolicy`; see
[`widgets/terminal.md`](widgets/terminal.md).

## Focus Sizing

`FocusSizing` is stack layout policy, not app focus policy. A `VStack` can expand its focused
keyed child in lazygit-style layouts:

```rust
use tui_lipan::{FocusAccordion, FocusSizing};

VStack::new()
    .focus_sizing(FocusSizing::Accordion(FocusAccordion {
        focused_min: 10,
        collapsed: 1,
        ..FocusAccordion::default()
    }))
    .child(panel_a.key("panel-a"))
    .child(panel_b.key("panel-b"))
```

`FocusAccordion::sticky` defaults to `true`, retaining the last focused child for sizing when real
focus leaves the stack. Set it to `false` to return all panels to normal sizing. Children need
unique keys for sticky tracking.

### Focused paste bubbling

After the focused widget declines pasted text, `Component::on_paste` receives it
in the owning component, then its ancestors. Editable children keep normal paste
handling. The hook sees current focus, and `KeyUpdate::handled` stops bubbling.
See [paste routing](components.md#paste-routing) for an editor-opening example.

## Focus in dynamic collections

Both tab strips retain focus on the strip when a controlled ID disappears.
An enabled fixed document can still receive selection. Actions and disabled items
are skipped by navigation. Each focusable accordion header is its own stop.
A collapsing body releases focus as exit begins. See the [focused widget keys](keybindings.md#focused-tabs-and-section-headers).

## Development reload

Under a native [development reload](components.md#development-reload), a
focusable control can regain keyboard focus when its `.key(...)` is unique
across the mounted tree and its widget kind still matches. A capturing
overlay keeps focus inside it. Missing or ambiguous targets leave the new
app's ordinary focus resolution in place.

Use stable, non-sensitive keys for scrollable views as well. The runner
can restore scroll offsets for `ScrollView`, `List`, `Table`, `DocumentView`
and `TextArea`. The current layout and application-controlled offsets take
precedence. Save selections, draft text, cursor and selection anchors through
your component hooks. Pointer grabs, ongoing drags and undo history start fresh.
