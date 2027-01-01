# Architecture

This document is the implementation-aware architecture map for tui-lipan. It is
intended for contributors and maintainers who need to understand how the runtime
is assembled across modules.

It deliberately avoids duplicating API reference material. For user-facing APIs,
use the focused docs:

- [Quick start](quick-start.md) for app setup, features, and imports
- [Components](components.md) for lifecycle, state, commands, and nested components
- [Focus](focus.md) for focus traversal and scoped key bubbling
- [Keybindings](keybindings.md) for keymap files and chord APIs
- [Styling](styling.md) for style, color, length, and theme behavior
- [Widget reference](widgets/index.md) for per-widget APIs
- [Widget authoring](widget-authoring.md) for adding or changing widgets

## Design Goals

tui-lipan shares one component model across terminal, desktop, browser and
headless hosts. Its runtime draws on React and Elm.

- User code defines `Component`s with typed `Message`, `Properties`, and `State`.
- `view()` returns a declarative `Element` tree.
- The runtime expands nested components, reconciles to a realized node tree, routes
  input, and renders.
- Builder APIs are primary; `ui!` and `rsx!` are syntax sugar over the same model.

Core architectural constraints:

- Keep the cell buffer and platform types private.
- UI tree and component state are single-threaded.
- Background work returns through `Command` / `CommandLink` messages.
- Mouse, focus, hover, overlays, and scrollbars are routed through precise runtime
  hit-testing instead of ad-hoc widget-local coordinates.

## Runtime Flow

```text
terminal event
  -> AppRunner input dispatch
  -> widget callback or scoped key bubbling
  -> scoped message queue
  -> Component::update / Component::on_key
  -> optional Command scheduling
  -> CommandLink::send(...) back to queue
  -> view expansion if dirty
  -> reconcile + layout
  -> render
```

The important boundary is that component state only mutates on the UI/runtime
thread. Commands may perform background work, but they communicate back by
sending typed messages into the same scoped queue.

### Native development reload

With `dev-reload`, a supervised native runner checks for a reload request
between passes. Only an active session adds a 40 ms deadline to the event
loop. The supervisor gives each launch a private directory through
`TUI_LIPAN_DEV_RELOAD_V1` and publishes its PID in `owner`. This prevents
processes that inherit the environment from joining the same session.

The runner consumes `restore` before mounting, rebinds [interaction state](focus.md#development-reload)
after layout and creates `ready` after the first frame and listener setup.
With a `report` marker the runner writes aggregate outcomes to `restore.json`
before readiness. The supervisor only publishes known counts and status
values in the [event stream](automation.md#inspect-a-development-reload).
A `stop` marker requests shutdown without a checkpoint. A `failed` marker
carries a short plain-text diagnostic. A `reload` marker requests a
checkpoint on the UI thread.
The runner publishes `saved` by rename only after a complete write, runs
shutdown and drops its terminal guard. A rejected save removes the request
and keeps the app running. Only a successful exit with a completed checkpoint
allows the supervisor to start the replacement. No pointers, commands or
terminal handles move between processes.

A supervisor can opt in to a continuous fullscreen view with `hold`.
On Unix this requires terminal output. On Windows the supervisor checks
both console handles, enables processed output and VT processing, then
reads the output mode back. This lets it release the screen even if no
replacement reaches the native runner. It restores the original console
modes after releasing the screen. A failed probe leaves each launch in
charge of its own terminal teardown.

After a successful checkpoint the runner acknowledges with `held`, releases
input modes and keeps the last frame visible. The next launch sees `resume`
and repaints every cell in its first synchronized update. Switching to inline
releases the screen before mounting. A fullscreen guard records `adopted`
on entry. Session teardown renames it to `released` after the guard drops.
A leftover `adopted` marker signals an abrupt exit requiring supervisor
cleanup. The supervisor preserves the previous executable and checkpoint
until readiness and makes at most one recovery attempt. Ordinary exits and
older supervisors keep the normal teardown path.

On Unix a fullscreen runner that receives no bytes during the basic
capability probe writes a `silent` marker. The outgoing runner still drains
the outstanding reply before restoring terminal modes. On the same held
screen the supervisor forwards `resume-silent`, allowing the next process
to use the same conservative defaults without sending another query.
An inline surface, a UTF-8 check, host color queries, additional graphics
queries or an unsettled probe in the new process requires a fresh probe.
Responding hosts always negotiate on startup.

Hosted, web, headless and test runners share the component API. They never
join the native supervisor or read its environment.

## Module Map

Primary runtime modules:

| Area | Modules |
|------|---------|
| App orchestration | `src/app/`, `src/app/runner/` |
| Runtime core for app/tests | `src/runtime.rs` |
| Component and element model | `src/core/` |
| Nested component registry | `src/core/nested/` |
| Realized node tree | `src/core/node/` |
| Layout and reconciliation | `src/layout/` |
| Input dispatch | `src/app/input/`, `src/app/runner/` |
| Overlay state and routing | `src/overlay.rs`, app runner overlay handlers |
| Cell painting | `src/render/` |
| Terminal presentation and lifecycle | `src/backend/` |
| Headless test runtime | `src/test_backend.rs` |
| Host API | `src/host/` |
| Widgets | `src/widgets/` |
| Styling and themes | `src/style/` |

Keep backend-specific types inside `src/backend/` and app/runner internals. Public
types should remain crate-owned.

## Trees

tui-lipan uses two main tree representations.

`Element` is the declarative tree returned by `view()`:

- keyable for stable identity
- cloneable
- stores layout constraints
- stores widgets, group wrappers, and nested component placeholders

`NodeTree` is the realized runtime tree after expansion and reconciliation:

- stable `NodeId` values from an arena plus generation
- computed rects
- parent/child links
- widget-specific runtime payloads

The `NodeTree` is used by rendering, focus traversal, hit-testing, hover testing,
scrollbar routing, overlay routing, and pointer capture.

## Reconciliation

Reconciliation lives under `src/layout/reconcile/` and is epoch-based:

- Existing nodes are reused when shape, type, and key permit.
- Keyed children preserve identity across reorder.
- A [component state key](components.md#component-state-keys) reserves its instance
  across parents. Reconciliation can locate the live group by component scope and
  reuse its subtree at the new location. Exit animations keep their frozen copy.
- Unkeyed children fall back to order-based matching.
- Removed nodes and nested component instances are swept after the epoch.
- Capability flags such as hoverability, mouse-move handlers, and animated nodes
  are tracked incrementally to avoid extra full-tree scans.

Nested components are expanded before layout. Each expanded nested subtree is
wrapped in a layout-transparent group that carries scope metadata for message and
key routing. See [Components](components.md#nested-components) for author-facing
usage.

Each mounted component has a stable link to its enclosing context scope.
Providers update their shared value and generation during expansion. Retained
descendants and scoped refreshes follow these links to the nearest provider,
even when an intermediate component skips its view. A memoized read tracks
the generation. A [selector](components.md#selecting-part-of-a-context-value)
can accept a newer generation when the selected result compares equal.

## Layout

The layout engine lives in `src/layout/`.

Current sizing model:

- Containers and fill widgets (inputs, editors, lists, tables, trees, bars) default to `Flex(1)` on their main axes.
- Content-sized widgets (`Text`, `Button`, `Checkbox`, `Badge`, `Spinner`, …) default to `Auto`. See [Widget defaults](widget-defaults.md) for every widget's exact defaults.
- Sizing is expressed with crate-owned layout types such as `Length`, `Size`,
  `Rect`, `Padding`, `Align`, and `Justify`.

Key implementation areas:

- measurement in `src/layout/measure.rs`
- stack algorithms for `VStack` and `HStack`
- min/max/focus/collapse constraints via `LayoutConstraints`
- overlay roots laid out relative to viewport bounds

Measurement carries a scoped ancestor-chrome context while descending through
`Frame` children. This lets element-tree measurement account for integrated
scrollbar tracks before runtime nodes exist. The per-element and shared measure
caches include that context in their keys, and the scope guard restores it after
each frame child is measured.

For app-author layout usage, see [Styling](styling.md) and
[Layout widgets](widgets/layout.md). For contributor guidance, see
[Widget authoring](widget-authoring.md).

## Input Routing

Input dispatch is intentionally thin. It should resolve the target and delegate
behavior to widgets, component scopes, or overlay policy rather than embedding
large widget-specific behavior in the runner.

On Unix, the UI thread waits for terminal input, resize signals and background
work together. The fullscreen reader checks its event queue before sleeping.
Background producers queue their events before writing to the wake pipe.
The inline and fullscreen readers share an incremental decoder in
`src/backend/unix_input/`. It keeps partial sequences between reads and
emits keys, pointer events and host replies in wire order.
Startup probes use the same frame boundaries. Bracketed paste stays opaque,
including any bytes that look like terminal replies. The fullscreen reader
applies a pixel-mode acknowledgement before decoding the next pointer report.
Inline cursor queries queue any keys that arrive alongside a reply. Windows
continues to read console events through Crossterm.

Keyboard flow:

- Native and web hosts convert keyboard input to crate-owned `KeyEvent` values.
  Shortcut parsing and event matching share a typed step made of `KeyCode` and
  `KeyMods`. Labels and config spellings are derived from these steps.
- Focused widgets get first chance.
- Unhandled keys bubble by component scope from child to parent to root.
- Focus traversal is handled centrally, including overlay-local traversal.
- Keys and pastes already queued behind one being handled (an unbracketed paste, key
  repeat, scripted input) each run their update and reconcile the tree, but the draw waits
  for the last of them, within a few milliseconds, so a burst presents one frame.
- Messages are processed within a time budget per pass. When some are left, the pass goes on to
  input and drawing, its frame is paced, and messages of other threads stay in their channel.
- Input does not wait for that budget. It is handled before more messages are taken, after those
  the last input sent. The messages it sends, and those they send, are then taken whatever the
  budget, and the frame that answers it is drawn before any more are. Drawing takes only the
  messages rendering sent.

Mouse flow:

- Deep hit-testing resolves the target node, including overlay z-order rules.
- Click, drag, scroll, move, and scrollbar thumb drags use explicit routed state.
- Motion and scroll streams may be coalesced for render efficiency.

Primary and secondary pointer picking share traversal, clipping and overlay ordering, but
use separate widget capabilities. `has_on_click` describes primary-button behavior;
`has_secondary_click(button, mods)` answers for the pressed button and held modifiers.
Context menus and eligible right drags accept Right; middle-click callbacks accept Middle. Secondary-only
widgets cannot become ordinary click targets or advertise semantic Click actions.
Secondary hit refinements receive the button and modifiers too, keeping diagram geometry independent
of primary callbacks. Passthrough layers and overlays cannot treat a handler for one
secondary button as a target for another. MouseRegion picking and drag dispatch both use
`accepts_drag_press`, sharing callback eligibility and required-modifier matching.
An ineligible modifier-gated drag does not block a lower context menu in a
passthrough layer or overlay. A region's own context menu remains independent
of its drag modifier requirement.

`SecondaryPress` carries the original mouse event, candidate node rect and ancestor
integrated-scrollbar edge. Picking and dispatch share non-emitting target resolvers:
a row index, document event, mapped diff source row, or exact content viewport. A
rejected point stays transparent to lower passthrough layers and non-capturing overlays.
Tab bars intentionally accept background targets and report a `None` item index.

Context-menu routing walks the hit node's ancestors once. `WidgetNode::dispatch_context_menu`
resolves typed targets in each primitive; a shared emitter combines the target with the
original `MouseEvent`. List-based composites forward and translate that event into their
own model identity. The dispatcher owns drag/release suppression centrally, so callbacks
can open overlays or remove their targets safely. List and Table rendering and primary/
secondary hit testing share the standalone-scrollbar content rectangle, including its gap.

For behavior-level documentation, see [Focus](focus.md), [Keybindings](keybindings.md),
and [Events](events.md).

## Commands

Commands preserve a single-threaded UI tree while allowing concurrent I/O or
compute work:

- `Command::on_ui_thread(...)` runs an action synchronously on the UI thread.
- `Link::command(...)` submits background work.
- `Link::command_after(...)` waits on the session clock before submitting background work.
- `Link::command_keyed(...)` applies a `TaskPolicy` to background work with the same key.

External full-screen subprocesses such as `$EDITOR` must use UI-thread terminal
handoff rather than a background worker. See [External programs](external-programs.md).

## Borrow discipline

The runtime is single-threaded and shares mutable state through `Rc<RefCell<…>>`
(message queue, overlay manager, contexts, theme, caches). `RefCell` enforces
borrow rules at runtime, so a re-entrant borrow panics (`already borrowed`)
instead of being a compile error. Two structural choices plus three conventions
keep this from happening.

Structural guarantees:

- **Component state is owned, not shared.** `RuntimeCore` holds `component: C`
  and the `ComponentRegistry` by value; `update` takes `&mut self` and `view`
  takes `&self`. A component cannot re-enter its own `update`/`view` through a
  `RefCell` — the borrow checker prevents it at compile time.
- **Callbacks are deferred.** A callback enqueues a typed message rather than
  running synchronously, so user code never executes while `view` holds a borrow.

Conventions for the shared `RefCell` cells — **never hold a borrow across
`update`, `view`, a callback, or a recursive layout/expand call**:

- *Pop in a temporary block*, then process outside the borrow:
  ```rust
  while let Some((scope, msg)) = { self.core.queue.borrow_mut().pop_front() } {
      let level = self.core.update_from_boxed(scope, msg)?; // borrow already released
  }
  ```
  This is why `update` can safely enqueue more messages while the queue drains.
- *Drain then `drop`* before re-entrant work: `borrow_mut` → collect into a
  `Vec` → `drop(guard)` → process.
- *Scope each borrow narrowly* — release a `borrow()` (a block or single
  statement) before taking a `borrow_mut()` of the same cell, and write caches
  only after child recursion has returned.

When adding shared state, keep borrows this short rather than introducing a guard
type; the conventions above are the load-bearing invariant.

## Rendering

The [shared renderer](design/native-renderer.md) walks realized `NodeKind` values
in `src/render/tree/`. Widget renderers paint into a clipped
[lipan-render](https://github.com/tui-lipan/lipan-render) grid. Its cells,
painting pass and damage helpers stay behind the framework's existing APIs.
The terminal presenter in `src/backend/terminal/` uses the library's
changed-cell iterator and output runs. It owns viewport placement, console
policy, trusted graphics and flushing. The terminal guard owns raw mode, alternate
screen, mouse capture, keyboard negotiation and panic-safe restoration.
On Unix the presenter writes VT sequences directly and `unix_input::tty`
holds the original termios settings and descriptor until restoration. On
Windows the presenter uses Crossterm for commands that need console APIs.
Unix tests use the same adapter to check the bytes sent to the terminal.

Render invalidation has three broad levels:

- full: rebuild view, expand, reconcile, layout, and draw
- layout-only: reuse expanded view where possible, then reconcile/layout/draw
- paint-only: redraw the existing realized tree

Renderer responsibilities include clipping, overlay clears, chrome frames,
scrollbars, and widget-specific painting.

`Text` and `DraggableTabBar` fit single-line labels with the same window code.
The marquee samples the render clock for a column offset. The label window
reports hidden columns to the ordinary visual-effects pass. The pass uses the
label's allocated bounds for coordinates and the ancestor clip for visible
cells. Animated labels report their paint interval to the existing effect
scheduler, and a full paint clears clocks for labels it did not visit.

`AsciiCanvas` playback samples the same clock. A shared sequence keeps its starting
instant through layout and style changes. A full paint stops requesting ticks for
invisible sequences. Document previews share image placement and clipping with
`Image`. Their non-text rows use the label’s source line and contribute no copy bytes.

### Frame contract

A draw writes a native `Buffer`. Each lead cell stores its width. Continuations
point back to the lead. Underlines, links, surface coverage and background
ownership travel with the cells through scrolls, overlays and partial paints.
A [host](hosting.md) reads the retained cells directly through `CellGrid`.

`Presentation` in `src/app/presentation.rs` tracks the retained frame, pending
damage and the tokens waiting for a particular generation. Each damaged row
covers complete glyphs. A presenter can omit a change its output cannot express.
The terminal compares against its own expected screen, including any scrolls
it issued. Graphics may also suppress text or request a fresh write.

A successful, undiscarded flush commits the terminal frame, image uploads and
retired placements together. Losing a frame invalidates the output baseline
and forces a full redraw.

On Unix, the fullscreen presenter can reuse the last foreground color across
successful frames. It resets other attributes and nondefault backgrounds at
the end of a draw. Raw output, erases, scrolling, terminal handoff and exit
release the foreground. After lost output the next draw resets the rendition
before writing cells. Inline draws keep their own per-draw resets.

#### Images

A paint is told where its images go (`image_target.rs`), and leaves them there when it ends:

- A terminal backend gets the native graphics scene of the terminal panes that qualify for Kitty
  placements: exact pixel geometry, a measured cell size, no overlap within a z plane, at most 512
  regions. Everything else is composed into cells. The scene is committed when the flush succeeds.
- A host that draws images itself gets all of them, with none of those rules. The paint marks the
  cells an image covers, so that what is painted later over a cell hides the image there, and
  restores their text at the end (`renderers/image/host_scene.rs`). `HostImages` keeps the scene
  across partial paints and names its sources. A partial paint that cannot tell where an image shows
  asks for a complete one.
- A capture gets the pictures.

In tests, every partial paint is compared with a full one, and every frame's damage is applied to
what the previous frame showed.

### Mouse copy results

The clipboard provider decides when a write completes. The service reports an immediate result
after releasing the provider borrow. For a deferred write the provider keeps the callback for
that request until the host replies or the browser promise settles. A secondary PRIMARY write
has no callback when the same selection also goes to the regular clipboard.

### Web runtime wakeups

Each `WebTerminal` registers its browser task's waker with the runner's command wake signal.
Component dispatch and command replies wake the same task. It drains queued messages through
`TestBackend::pump` and presents a dirty frame using the same previous frame as page input.
The task holds a weak reference to its terminal. Dropping the terminal disconnects the wake
hook and schedules the task's final poll so late replies cannot update the page.

The [React and Solid adapters](web-backend.md#react-and-solid) use this same
wake path. Each mounted component owns its own xterm and WASM handle. A prop
update can send a message through that handle. A different handle constructor
or unmount disconnects the resize observer and releases both resources.

### Hosted runtime state

An opt-in native host can [reflow prose](hosting.md#reflowing-document-prose)
inside a document's existing row allocation while keeping controls and labels
on the cell grid. Paragraphs travel with each retained surface. The framework
derives style runs and selection from the painted cells. A code paragraph
keeps one source line and all its spaces. Hosts can opt in to link hit
testing and read underline styles from the source grid. Rows crossing a moving
clip stay tied to their source rows.
Hosts can retain each line's glyph-to-cell map until the next presentation.
Changes to the paragraph invalidate damage alongside the drawing list.
When a desktop requests reflow, the pane sends the line range, column count
and wrap spaces. The desktop rebuilds each paragraph from the composed
cells and text operations, including any selection and host color transforms.
The pointer report retains the displayed row as well as the source position.

Several `HostedApp` instances can share a UI thread. The runner owns input, focus, IME state,
keymap state, clocks, animation registries, clipboard replies, host services, window and drag
requests, image scenes, presentation generations, and wakeups per app. Host callbacks can drive
another app on that thread.

For [native drawing](hosting.md#native-drawing-in-a-window), each retained
surface owns its cell fallback and the pixel operations derived from that paint.
Geometry preserves cell text unless the host explicitly requests shaping.
The runner compares operations before settling damage, including when a view
turns native drawing off or back on. An in-process window
borrows the result and a native pane serializes it. Composing embedded panes
after local drawing keeps each app responsible for its own surfaces.
[Positioned drops](hosting.md#routing-drops-between-panes) use those same
composed clips. The outer runner negotiates a copy and ties the incoming data
to the recipient connection before sending a complete input packet.
Frame operations use the label and decoration geometry from cell paint.
Only a complete outer frame can change a surface contour. A native host can
draw the exposed half of a label or integrated thumb outside that contour
while retaining the original surface clip and the framework's hit regions.

| Shared state | Behavior with multiple hosted apps |
| --- | --- |
| `HOSTED` in terminal handoff | Counts live hosted apps on the thread. Construction acquires a guard before component code runs. Teardown releases it after unmount and destructors. |
| DevTools log context and suppression | Scoped to the active runtime and restored on return. Commands carry a weak subscription on workers. A disabled or dropped window has no active sink. The single terminal runner owns the fallback subscription. Debug file and stderr output are process-wide. |
| DevTools memo and view diagnostics | Scoped to the active app. A batch that reconciles ahead of a paint keeps its diagnostics until that app draws. |
| Terminal input, handoff and console modes | The input coordinator and its handoff slot, startup response buffer, terminal palette and capability probes, keyboard and pixel-mouse modes, panic restoration, job control, and terminal drag registrations belong to the attached TTY. Hosted input and services bypass them. |
| Terminal graphics picker, protocol encoder and presentation staging | The picker and pause state, protocol-ready wake and epoch, native IDs and retirements, and Kitty upload, placement and composition scratch serve terminal output. Hosted draws use the runner's own image target and cell size. |
| Draw and layout scratch | Render palettes, backgrounds, highlights, caret placement, preedit and its text line, animation registry and paint areas, terminal presentation token collector, glyph memo, layout context, image cell size, and drag collapse hint are scoped to a paint or reconcile. An inner scope restores its caller's state. |
| Layout, source, syntax, font and widget caches | Shared by input key or used as scratch for one operation. This includes document and diff data, image dimensions and decode invalidation, glyphs, sparkline geometry, syntax sets, effect replay buffers, and the default theme and keymap. Cache eviction can change reuse. |
| Native and Web task executors and timers | Shared workers carry each command's runtime and scope. Keyed cancellation and controlled-clock timers use runtime identity. |
| Shared-memory and file snapshot staging | Pools, budgets, deferred deletion and unique filenames manage shared process resources. Each image retains its own lease. |
| Identity counters and deferred callbacks | Runtime, terminal stream, file and text sentinel counters assign unique IDs. Deferred text metadata callbacks are looked up by their operation's token. |
| Diagnostic counters | Mouse, terminal graphics, allocation and cache counters are deliberate aggregates at process or thread level. The runner does not use them to schedule a window. |

### Local application panes

The [optional local connection](hosting.md#native-application-panes) keeps a
second presentation of the foreground app on its UI thread. The terminal
paint remains authoritative for PTY output and presentation acknowledgments.
A worker sends bounded snapshots and receives pointer, scrolling, explicit file
drop and input method events. A host that opts in can attach an accessibility
outline from the composed snapshot to the terminal node. The host supplies
the namespace, translates bounds and limits focus to the active pane. The
outline is read-only unless both sides enable
[focus and activation](hosting.md#routing-accessibility-actions). The app
checks the snapshot generation and the current visible actions on its UI thread.
Hidden panes revert to terminal semantics. The app maps visible widget state
to clipped pixel primitives
alongside the cells. The desktop can shape and measure the text, then map
glyph positions back to the original cell targets. The desktop owns the
surface identifiers, placement, clipping and damage for each connected pane.
The shared handle lets a new app frame trigger paint without rebuilding
the multiplexer layout. A disconnected pane needs no new output to show its PTY.

## Motion

The [motion preference](components.md#motion-preference) belongs to one app. The tree
resolves movement before layout and tracks which clocks can request a frame. The animation
registry applies the same preference to keyed values and the scoped render clock. Session
time remains available to commands and overlay expiration.

## Overlays

Overlay primitives are implemented as portal-style roots plus centralized overlay
manager state. The app runner owns routing policy for focus capture, pointer
capture, outside/escape dismissal, toast ticking, and overlay-local tab traversal.

In inline viewport mode, root overlays are intentionally suppressed. See
[Inline mode](inline-mode.md) and [Overlay widgets](widgets/overlays.md).

## Session and automation boundary

`RuntimeCore<C>` owns component state, scoped messages, commands, nested
components, and reconciliation. Session-facing frontends add lifecycle,
interaction state, viewport, clock, rendering, and coherent committed
generations around that core:

```text
RuntimeCore<C>
      |
SessionEngine<C>
      |
AppRunner<C>
      +-- the terminal's loop
      +-- HostedApp
      +-- TestBackend
            +-- AutomationSession
            +-- WebTerminal
```

Typed `AutomationStep` values are the operation boundary. Scripts, recordings,
environment captures, live control, and future transports compile into that IR;
they do not inspect or mutate `NodeTree` directly. Semantic selection runs
against the last committed hierarchical `SemanticTree`, whose public form never
contains `NodeId`.

The optional [MCP bridge](automation.md#live-mcp) negotiates a restricted
control socket. On the UI thread, the runner projects only approved semantic
fields, checks the exact target and action, then dispatches directly to the
validated control. Focus and text edits share the hosted semantic operations.
The session executor drains queued work before selection and after dispatch.
Synchronous messages retain their agent origin across the queue.

Each runtime owns an immutable clock mode and runtime-scoped timers. Controlled
timers are excluded from the global realtime worker and run only through
explicit advancement. The persistent headless loop drains control requests,
runtime timer deadlines, and command output on the same UI thread.

## Testing

`TestBackend` drives the `AppRunner` a real app runs on, one call at a time: input
goes through its dispatch, and frames through its reconciliation. It differs in that
nothing happens between calls, and that every frame rebuilds the view. Prefer it for deterministic component tests that should not enter
terminal raw mode.

## Architectural Invariants

These invariants should remain true unless the architecture is intentionally
redesigned:

- Public API uses crate-owned types, not backend types.
- Component and UI tree state mutate on the runtime thread only.
- Async/background work returns through typed messages.
- Keyed nodes and nested components preserve identity across reorder.
- Focus, hover, mouse, scrollbar, and overlay routing are centralized over the
  realized node tree.
- Overlay focus/pointer capture and dismiss behavior are explicit runtime policy.
- Primitive widget variants are closed and framework-owned; application-level
  extension uses composition and the built-in `CustomWidget` leaf.

### Closed primitive widgets

`ElementKind` and `NodeKind` are deliberately closed internal enums. Exhaustive
dispatch keeps layout, reconciliation, hit-testing, scrollbar routing, and
backend rendering predictable, while preserving the rule that public APIs use
crate-owned types.

Apps and external crates extend tui-lipan by composing existing primitives in
`Component`s, view helpers, or composite widget structs that return `Element`.
[`CustomWidget`](widgets/custom.md) accepts application measurement and drawing
callbacks within that closed set. Its scoped canvas writes through the shared
cell renderer. Optional drawing reuse stays local to the reconciled node.
Adding a new primitive is a framework-contributor task and should follow the
triage criteria and wiring checklist in [Widget authoring](widget-authoring.md).

This is a fast-moving prototype. Prefer improving the architecture over preserving
obsolete internal shapes.

### Persistent native terminal graphics

The retained terminal graphics store remains the source for replay, composition, recording, and
capture. Native Kitty rendering stages a desired scene identified by terminal node, logical image
incarnation, logical placement, and compacted region. Uncovered scanline intervals merge vertically
when their host and source pixels are contiguous. More than 512 regions selects composition.
Before either presentation is chosen, including a graphics-only update, a placement that one
opaque placement above it covers completely is left out. Opaque means RGB pixels certain to decode:
a compressed or short payload, or one that already failed, never hides anything. Video streamed
as anonymous frames stacks each frame over the last, so only the newest is presented, natively when
it qualifies, instead of composing the whole stack.

`HostBackend` owns the committed sources and placements. Sources retain client-local image IDs
across revision changes. Placements retain `p=` IDs and only emit commands for changed geometry or
source revisions. Producer retransmission retires all old direct and virtual placements. A new
`a=T` placement has a fresh lifetime and replaces the retired host placement, while its source
upload can reuse the existing host image ID.
Frame staging is transient; no committed scene lives in a thread-local cache.

The backend prepares a scene transition before drawing cells and promotes it after a successful
flush without discarded output. Failed or discarded output retains the transition for recovery,
including upload handoffs and retired resource ownership. A recovery frame re-establishes sources
and placements omitted by partial repaint. Composition removes obsolete native placements before
composed cells draw. Fresh backend lifetimes allocate and upload their own complete scene.

#### Cached native presentation plans and host reports

A successful native scene transition retains each terminal's content rectangle, clip, occlusions
and measured cell geometry in the host backend. Graphics-only frames validate the layout epoch,
complete live-terminal geometry, overlay geometry, effect and backdrop generations, host geometry
and capability before reusing those plans. Native eligibility is rechecked against the new
placements; unsupported overlap, scaling or excessive region counts widen to ordinary paint.

The renderer stages presentation tokens only for visible terminal content. The runner delivers a
batch after the frame's host writes and flush complete without output being discarded. Offscreen
renders suspend token collection. Direct graphics presentations use the same post-success observer
and committed plan visibility. Host output failure leaves the transition pending and emits no
presentation report.

### Component expansion stack usage

Component expansion selects a container-specific helper before moving the element
parameters. Keep the dispatch match limited to selecting a function pointer, then
call it once. A match that moves the parameters separately in every arm reserves
space for each move in an unoptimized build. Likewise, combining all container
implementations in one recursive function reserves stack space for unrelated
branches at every depth.

The nested-component regression wraps a component in pointer, drag, frame and
popup containers and expands it twice on the default test stack. Keep this test
on the default stack. Raising `RUST_MIN_STACK` would hide expansion regressions.
