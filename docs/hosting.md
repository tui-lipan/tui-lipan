# Hosting

For a remote terminal, run one app [per SSH login](#openssh-forced-command)
or [reconnect to a running app](#reconnect-over-ssh) on a personal account.
For a window or another environment that provides its own event loop, use
`tui_lipan::host` and [drive the app](#driving-an-app) yourself.

For a browser page, mount a [WebTerminal](web-backend.md) directly or use the
[React or Solid adapter](web-backend.md#react-and-solid).

For a host that only needs to draw a cell grid or emit ANSI, see
[lipan-render](https://github.com/tui-lipan/lipan-render). Hosted applications
still receive the framework's borrowed presentation surfaces and acknowledge
each generation. No application changes are required.

## Native drawing in a window

Enable the `native-render` feature and set `profile.native_rendering = true`
on the `HostProfile` you pass to `HostedApp::new`. The app uses the same
widgets, theme, layout and hit regions as in a terminal. Each surface borrows
a list of `NativePrimitive` operations for controls and frames alongside its
complete cell grid. Labels, buttons and documents keep their cell spacing.
Leave the setting off (the default) for a grid-only host.

With native rendering enabled, choose which text the window shapes.
Both options default to `false`.

| `native_text` | `native_paragraphs` | Eligible labels and buttons | Eligible document lines |
| --- | --- | --- | --- |
| `false` | `false` | Grid | Grid |
| `false` | `true` | Grid | Shaped with optional reflow |
| `true` | `false` | Shaped | Shaped within each row |
| `true` | `true` | Shaped | Shaped with optional reflow |

Enable either option only if the host can map shaped text hits back to cells.
Discard old hit maps whenever the host replaces a surface's drawing list.

Coordinates are physical pixels relative to the surface. Apply its origin,
clip and opacity. Interpret the operations together with the original cells.

- Before painting, use `Contour` for the outer panel background, rounded
  clip and shadow. Its bounds can be smaller than the surface allocation.
- Suppress fallback glyphs in the `replace` area of each operation you draw.
  A `Mask` clears the original cell backgrounds and clears glyphs only when
  `glyphs` is true. Keep all other cell backgrounds.
- Draw boxes and text in order above the cells and below foreground images.
  For `Label`, lift the glyphs from the source `rect` once, apply `offset_x`,
  then clip to the label gap. Frame headers and footers interrupt the border
  only across their original cells, including spaces in the label.
  Map shaped text hits back to the original cells. Badge labels and lines
  containing private-use icons keep their grid spacing on native hosts.
- Let labels and `Accent` marks extend past the contour within their
  own clip and the enclosing surface clip. An integrated thumb straddles the
  stroke. An overlay title or footer can use the panel background as a glyph
  outline where the backdrop would obscure it.

Use the supplied radii for [frames and overlays](styling.md#overlay-chrome-native-hosts-only).
A host should keep inline cell backgrounds square when drawing a label or
accent over them. Only a frame flush with a separate modal, popover or toast surface defines
its outer contour. The surface reports a zero corner radius for a sharp
border, including when a focused frame switches to a sharp style.
Each labeled edge moves in half a row to cross the label.
Padding and content stay in place. Inset frames keep their own borders.
The complete grid remains available for terminal output and grid-only hosts.
A changed or removed list gives the surface `Damage::Full`, even when cells
are identical. Acknowledge the frame as usual so skipped updates can be retried.

[Native application panes](#native-application-panes) use the same drawing
path with grid text by default. Each embedded app supplies its own operations.

An app can switch to its cell drawing at runtime by calling
`ctx.set_native_rendering(false)` in its root view. This also suppresses
rounded clips, shadows and embedded panes' native operations on that paint.
Passing `true` restores the host's configured capabilities. The choice
persists until changed and leaves terminal output alone.

### Reflowing document prose

A window that previously enabled both text options can now set
`profile.native_text = false` and keep `profile.native_paragraphs = true`
to shape only `DocumentView` content. Each `Surface::paragraphs` entry covers
visible rows from a single source line. Fenced code uses `NativeFont::Mono`
and preserves indentation, repeated spaces and trailing spaces. Measure the
full advance including whitespace. The grid, scroll range and layout stay intact.

Set `profile.native_links = true` together with `native_paragraphs` to include
links. Leave it off to keep linked rows on the grid. A host that opts in
must draw link underlines and map clicks and hover to the original cells.

1. Call `paragraph.reflow_styled(|text, spans| ...)` to measure uncompressed
   pixel widths at `paragraph.size`. The first span starts at byte zero. Each
   later span changes the font, weight, slant or color at a UTF-8 byte offset
   in that slice. Use the same shaping and bidirectional layout for measurement
   and drawing. A single-style host can keep using `paragraph.reflow`.
2. On `Some(lines)`, suppress the glyphs in the original `replace` rectangles
   and replace the operations in `paragraph.primitives` in display-list order.
   If `paragraph.backdrop` is set, fill the entire `paragraph.rect` with that
   color to clear old highlights, including unused rows. Apply the paragraph
   and surface clips. Draw each `line.text` in `line.rect`, clipped to
   `line.clip`. Draw the backgrounds from `line.spans` under the corresponding
   shaped clusters so selected text keeps its highlight. For links, draw
   each `(bytes, style, color)` from `line.underlines(surface.cells)` beneath
   the corresponding clusters. `Color::Reset` follows the text color.
3. Save `line.hit_map()` and the final visual clusters with the presented
   surface. Each `NativeCluster` holds a UTF-8 byte range in that line, its
   horizontal advance from the left edge of the line box in pixels, and the
   shaping run's `rtl` flag. Include alignment offsets in advances and use
   one range per cluster, including ligatures.
4. Check the surface clip and subtract `surface.origin` from the pointer.
   Call `map.hit_test(x, y, &clusters)`. Only forward a link click or hover
   over an actual cluster. Hits in blank space snap to the nearest edge for
   selection. For a drag over unused rows below the final line, use that
   line's `map.end_hit()` to reach its logical end.
5. Call `pointer.set_text_hit(hit.fraction >= 0.5)` **before** changing the
   pointer coordinates. This preserves the displayed row for drag autoscroll
   and lets selection reach either end of a grapheme. Convert
   `(hit.column + hit.fraction, hit.row)` to pixels with the original cell size.
   Keep the vertical fraction within the line. Add
   `surface.input_origin(frame.cell_size)` and set the pointer's source cell
   and sub-cell position. An overscan row can fall outside the logical
   viewport. Keep such events inside the viewport to avoid hitting a neighbor.

If measuring fails or more rows would be needed, use the original operations
or draw the original cells to retain link underlines. The framework restores
skipped wrap spaces between visible rows. It keeps the edge rows of a moving
scroll surface in place so text never reflows into the clipped part of the
buffer. Code headers, unsupported decorations and obscured rows retain their
original paint.

## Native application panes

A fullscreen Unix app built with the experimental `native-pane` feature can run
from a normal shell in a compatible desktop multiplexer. The app still calls
`App::new().mount(root).run()`. The shell, app process and input stay attached to
the same PTY when a desktop connects or goes away. An ordinary terminal needs no
configuration. Inline and headless runs do not connect.

The app keeps one widget tree and one terminal layout. The desktop can draw
rounded controls, fractional progress and slider positions, image pixels,
scrolling layers and overlay shadows. By default, text stays on its original
rows. A borderless search field keeps its blank padding on focus. A list
item's description stays aligned to the right edge of its column, including
on rows with a gutter or extra padding. Custom glyphs and captions that no
longer match their visible cells keep their cell paint. [Overlay chrome](#frames)
applies to the same widgets in a standalone desktop window.

Shortcuts, focus and paste still travel through the terminal. The desktop can
forward pointer positions within a cell, two-axis scrolling including trackpad
momentum, and input method composition and commits over the local connection.
The app processes these through its existing event loop. A trusted host can
also request an accessibility outline, forward focus or activation requests
and send text and file drops.
The pane cannot issue commands to the host.

### Embedding a local app

1. Give each PTY incarnation its own absolute Unix socket path in
   `TUI_LIPAN_PANE`. Use a private directory owned by the user. Restrict
   connections to the local user and bind the peer to the correct PTY.
   Do not forward this environment variable to a different machine.
2. When displaying the pane, listen at that path. Send the eight bytes
   `LIPN\x02\x00\x00\x00` and two little-endian `u16` values for cell
   width and height in physical pixels, each from 1 to 512. Close and renegotiate
   if the metrics change. Use matching framework versions at both ends.
3. Read `host::PaneFrame::read_from` on a worker. Each frame is self-contained.
   Keep the latest complete frame, wake the UI and discard obsolete snapshots.
   The reader bounds the payload to 24 MiB, 16 layers, 262,144 cells, 16,384 drawing operations and
   4,194,304 image pixels. Close the stream on a decoding failure.
4. Enable both `terminal` and `native-pane` on the host. On the UI thread, create
   a `host::PaneFrameHandle` with the first frame and pass a clone to
   [`Terminal::pane_frame`](widgets/terminal.md#terminal-low-level) while the app
   owns the alternate screen. Call `handle.set(frame)` and return `Update::paint()`
   for later frames. Drop the handle from the view on EOF, handoff or pane exit.
5. For direct input, install `PaneFrameHandle::on_input` before sharing the
   handle. Queue each `host::PaneInput` on the same connection and return
   whether it was accepted. Call `PaneInput::write_to` on a worker in order.
   Leave the callback unset to use terminal input only.

A desktop that implements [paragraph shaping and hit mapping](#reflowing-document-prose)
can request document reflow by setting bit `0x08` in the flags byte immediately
after the version, for example `LIPN\x02\x08\x00\x00`. Combine it with other
flags using bitwise OR. Enable native rendering, paragraphs and links on the
host profile and forward pointer events through `on_input`. Keep the displayed
row when calling `set_text_hit`. The framework translates both the displayed
row and the source cell into pane coordinates for selection and dragging.
Use the original drawing operations whenever reflow cannot fit.

For a trusted local app, a host with accessibility active can send
`LIPN\x02\x01\x00\x00` instead of the usual prefix and set
`PaneFrameHandle::accessibility(true)`. Both sides must support this option.
After composing a frame, read `HostedApp::semantics()` or
`semantics_with_windowed_tables()`. Visible controls appear under their terminal
with host-relative bounds and distinct IDs. Only the focused pane passes focus
to its child. Names, public values and control states are available for reading.
The outline is read-only by default. Automation IDs, editor buffers and
masked values stay in the app.
A password field retains its `ValueSensitivity::Masked` marker without its
contents or length.
A host that captures its own `PaneFrame` can call `include_semantics` with
the tree for that frame. Trees over 256 visible nodes, 20 levels, 24 KiB of
labels and values or the 65,535-byte header budget leave the usual terminal
semantics intact. The same applies during cell fallback.

### Routing accessibility actions

To let assistive technology operate a trusted app, send
`LIPN\x02\x05\x00\x00` and set both `accessibility(true)` and
`accessibility_actions(true)` on its handle. Install `on_input` before sharing
the handle. Send packets marked by `PaneInput::is_accessibility_action()` only
to that connection, even if typing normally goes to several panes.

Use the node ID from the composed host tree with `HostEvent::SemanticAction`.
Send `HostSemanticActionKind::Focus` for `SemanticAction::Focus` and
`HostSemanticActionKind::Activate` for `Click` or `Toggle`. Accepting the
request focuses the terminal. The app checks the requested control again
before dispatch. It ignores stale generations and targets that have become
hidden, covered, disabled or private. Text edits and selection stay local.
If the queue refuses an action, nothing goes to the PTY.

### Routing drops between panes

In the outer app, [register for drops](drag-and-drop.md#accept-drops) and set
`PaneFrameHandle::drag_and_drop(true)` on each trusted local connection that
can handle a copy. Install `on_input` before sharing the handle. Only enable
this for a trusted recipient. The receiving root must also return true from
`Component::accepts_direct_drops` and handle [direct drops](drag-and-drop.md#direct-drops).
The terminal runner advertises this in each frame. If capturing frames
yourself, call `frame.accept_direct_drops(true)` before transmission.
`frame.accepts_direct_drops()` returns false by default, including for older senders.
Without both opt-ins, the outer app keeps its current drag protocol, including
any terminal multiplexer routing.

A window sends `HostEvent::DragAndDrop` with matching zero-based cells and
physical pixels within the content grid. Report positions outside the grid
as out of bounds. Never clamp a missing position to the first or last cell.
The framework tests the visible clip of each composed pane. Crossing a divider
ends the old preview and the new target gets the full offer. The pointer at
release determines the recipient, independently of keyboard focus. Drops on
other targets and offers without a supported MIME type still reach the
outer app's `on_host_drag_and_drop`.

The framework requests data only after release. It accepts copies of local
file URI lists and UTF-8 plain text, preferring files when both are offered.
A transfer stays on its original connection. A hidden or replaced pane, a
withdrawn opt-in, a rejected input queue or invalid data cancels delivery
without pasting elsewhere. The raw stream and encoded packet each have a
16 KiB limit. Text may contain tabs and line breaks but no other controls.
`PaneInput::is_drop()` identifies a completed drop so a host can forward it
once even when typing normally goes to more than one pane.

On Unix, call `PaneFrameHandle::drop_files(&paths)` on the intended recipient
after a user drops files onto a trusted pane. It sends one `FilesDropped` event
through the input queue. A true return means the worker accepted it. Do not
also paste the paths. The batch must fit in 16 KiB encoded, with up to 64
absolute UTF-8 paths, each at most 4096 bytes without control characters.
A window drop without an explicit target still belongs to the outer app.

The host needs room in `HostProfile::max_surfaces` for every layer of the
app and the host's own surfaces. A partial set could lose a dialog, so the
terminal remains visible until the complete set fits. The same fallback covers
mismatched dimensions, history, selection, text composition and overlapping
host controls. The app can reconnect while idle.

## OpenSSH forced command

[The SSH example](../examples/ssh_host.rs) runs one session counter per login.
OpenSSH owns authentication, encryption, PTY allocation and window changes.
The program uses `App::new().mount(Session).run()` on stdin and stdout.
It starts no listener or embedded shell and needs no `terminal` feature.
Enter increments the session's counter. Resize the window to see the cell dimensions
change. Press **q** or **Esc** to exit. Reconnecting starts a fresh process.

Build and try the program locally from the workspace root.

```bash
cargo build --no-default-features --example ssh_host
python3 scripts/smoke-ssh-host.py
# For an interactive run in a terminal
target/debug/examples/ssh_host
```

The Unix smoke test needs Python 3.9+ and a local PTY. It exercises key input,
resize, exit, terminal mode restoration and rejected requests without an SSH
server or network access. Pass a different binary path as its first argument
when using a custom target directory.

### Deployment example for an OpenSSH administrator

Build with `cargo build --release --no-default-features --example ssh_host`.
Use a dedicated unprivileged account, for example `lipan-demo`, with normal
OpenSSH authentication and a working login shell. Install the release binary
at an absolute path such as `/usr/local/libexec/lipan-ssh-host`. Keep the
binary, its parent directories and shell startup files under administrator
control. An example block for the end of `sshd_config` follows.

```text
Match User lipan-demo
    ForceCommand /usr/local/libexec/lipan-ssh-host
    PermitTTY yes
    DisableForwarding yes
    PermitUserRC no
```

Review the effective policy for the account before enabling it.
[ForceCommand](https://man.openbsd.org/sshd_config#ForceCommand) runs through
the account's login shell and applies to subsystem requests too.
[DisableForwarding](https://man.openbsd.org/sshd_config#DisableForwarding)
separately closes forwarding channels. Restrict client-provided environment
variables, including loader, shell startup, tracing and `TUI_LIPAN_*` settings.
A forced command alone does not sandbox an app. Keep shell escapes, file
browsers and external command execution out of a restricted session.

Connect from an interactive terminal with [`ssh -t`](https://man.openbsd.org/ssh#t).

```bash
ssh -t lipan-demo@example.org
```

Use a terminal type the client supports. The example rejects missing input or
output TTYs, extra arguments and any `SSH_ORIGINAL_COMMAND` before UI startup.
It never evaluates or displays client commands. Noninteractive commands, SCP
and SFTP are outside this account's purpose. A dropped connection can end
the process abruptly, so keep durable data outside per-connection UI state.

## Reconnect over SSH

Use a personal Unix shell account on the remote machine. OpenSSH handles
each login. Both launchers below keep your app running in its own PTY
through a network drop. Keep the restricted `ForceCommand` account above
separate. Anyone with access to your account can take over your sessions.

### With the Terminal widget

[`ssh_resume`](../examples/ssh_resume/main.rs) needs only the two binaries
on the remote host. Build and install them there.

```bash
cargo build --release --no-default-features --features terminal --example ssh_host --example ssh_resume
mkdir -p "$HOME/bin"
install -m 755 target/release/examples/ssh_host target/release/examples/ssh_resume "$HOME/bin/"
```

Connect from your local terminal. Keep the single quotes so the remote shell
expands `$HOME`.

```bash
ssh -t user@example.org 'bin/ssh_resume counter "$HOME/bin/ssh_host"'
```

Press **Enter** a few times. Press **Ctrl+G** to detach, then run the same
command in a different window. Your count survives. Resizing the window
resizes the app. A new connection takes over from the previous one.
Press **q** in the counter to end the session and remove its socket.

- Replace the counter executable with the absolute path to a trusted
  full-screen text app that takes no arguments. The name selects the running
  app until it exits. Use up to 32 ASCII letters, digits, underscores or hyphens.
- A background process owns the PTY and a `TerminalScreen`. It keeps reading
  output and answering terminal queries while detached. Each login gets
  a fresh `Terminal` widget with the current screen. **Ctrl+G** is reserved
  for detach. Clipboard requests and scrollback stay disabled.
- The process listens on a local Unix socket at `~/.lipan-sessions/NAME`.
  The directory must be private and owned by the account. Use a short path
  that fits in a Unix socket address. The host must allow processes to survive
  logout. Save durable data separately to survive restarts.

For a local check, run the build above without `--release`, then run
`python3 scripts/smoke-ssh-host.py --native target/debug/examples/ssh_resume`.
It exercises private PTYs without an SSH server.

### With tmux

[`resume-ssh-host`](https://github.com/tui-lipan/tui-lipan/blob/main/scripts/resume-ssh-host)
uses tmux on the remote machine.

From the checkout on the remote machine, install the launcher and the counter
in your home directory.

```bash
cargo build --release --no-default-features --example ssh_host
mkdir -p "$HOME/bin"
install -m 755 scripts/resume-ssh-host target/release/examples/ssh_host "$HOME/bin/"
```

Connect from your local terminal. Keep the single quotes so the remote shell
expands `$HOME`.

```bash
ssh -t user@example.org 'bin/resume-ssh-host counter "$HOME/bin/ssh_host"'
```

Press **Enter** a few times. Press **Ctrl+b**, then **d** to detach, or close
the terminal. Run the same command in another window. The count survives and
the app resizes to the new terminal. Connecting again takes control and
detaches any previous client. Press **Ctrl+b** twice to send it to the app.
In the counter, **q** or **Esc** ends the app. The next connection starts at zero.

- Substitute your own interactive executable's absolute path. It receives no
  arguments. Choose a short name with letters, digits, underscores or hyphens.
  The name selects the session. A different executable with the same name
  resumes the original app until it exits.
- Each name reserves a dedicated `tmux -L lipan-ssh-NAME` server for the Unix
  user. Keep `TMUX_TMPDIR` consistent between logins. The launcher skips
  personal tmux configuration. Anyone with the same account can take over.
- Use a UTF-8 terminal. If tmux reports a missing terminal, install the
  terminfo entry for the client's `TERM` on the remote host.
- The launcher turns tmux's `set-clipboard` off at every login. To allow
  bare OSC 52 writes from a **trusted** app, run
  `tmux -L lipan-ssh-NAME set-option -s set-clipboard on` from another
  shell on the remote host. The counter disables OSC 52 itself. Apps can
  also enable [passthrough](clipboard.md#osc-52-under-a-multiplexer)
  independently, so keep clipboard permissions under local terminal control.
- Detached apps keep running until they exit or the host stops them. Check
  that the host allows processes to survive logout. Save durable data
  separately so it survives restarts.

After the debug build above, `python3 scripts/smoke-ssh-host.py --resume`
tests connection loss, resizing, takeover, detach and quit with private local
PTYs and tmux. It needs no SSH server.

## Driving an app

A `HostedApp` is an app whose loop is the host's. It stays on the thread it was made on.

```rust,no_run
use std::sync::Arc;
use tui_lipan::host::{HostEvent, HostProfile, HostedApp, PixelSize, PresentOutcome, Wait};
use tui_lipan::prelude::*;

fn drive<C: Component<Properties = ()>>(
    component: C,
    wake: Arc<dyn Fn() + Send + Sync>,
    mut next_event: impl FnMut(Wait) -> Option<HostEvent>,
    mut present: impl FnMut(&tui_lipan::host::PresentationFrame<'_>) -> PresentOutcome,
) -> tui_lipan::Result<()> {
    let cell = PixelSize { width: 10, height: 20 };
    let mut app = HostedApp::new(App::new(), component, (), HostProfile::new(80, 24, cell), ())?;
    app.set_waker(wake);
    loop {
        match app.advance()? {
            Wait::Exit => return Ok(()),
            Wait::Now => {
                if let Some(frame) = app.frame()? {
                    let generation = frame.generation;
                    let outcome = present(&frame);
                    app.presented(generation, outcome);
                }
            }
            wait => {
                if let Some(event) = next_event(wait) {
                    app.dispatch(event);
                }
            }
        }
    }
}
```

`cargo run --example hosted` is a whole host without a window.

- `advance` handles what was dispatched, runs what is due and says what to wait for. Advance again
  after dispatching, after a wake, after a frame, and when `Wait::Until` has come. `Wait::Idle` means
  nothing happens without an event or a wake: there is nothing to poll.
- Events dispatched together are handled together. A burst of keys is one frame, in which each key
  acted on what the one before it produced; motion and resizes come to their last.
- A frame is the app's, not a copy, so its outcome is reported once it is let go. Until a frame is
  `Presented`, what it changed is part of the next. After `Lost`, the next frame is damaged whole.
- The waker can be called from any thread, and is called once until the app is advanced.
- A command that runs on the app's thread (`Command::on_ui_thread`) runs inside `advance`, and the
  host is not answered until it returns. Keep such work short, or the window stops responding.
- Dropping the app unmounts it. What it asked of other threads is not waited for.
- With `ClockMode::Controlled`, time passes by `advance_clock` alone: nothing moves, and no held
  frame comes due, until the host lets it.

Pass [`App::motion`](components.md#motion-preference) to `HostedApp::new` through its `App`
argument. The preference is local to that app. With motion off, spinners and continuous
effects allow `Wait::Idle`. A timed toast requests a wake at expiration.

## Services

`HostServices` is what a host can do besides showing frames: clipboard, title, pointer shape, the area
text is entered at (for an input method), notifications, URLs, the bell, colors, drag and drop. Every
method says `ServiceError::Unsupported` unless the host implements it; `()` is a host with none.
The runtime tells it the title and pointer shape as soon as they change, and the caret area after
the frame that changed it.

`ctx.host().activate(token, callback)` asks the window host to activate an existing window. Pass
the compositor's launch token when a launcher supplies one. The callback reports whether the
window gained focus or the host requested attention. Terminal hosts report `Unsupported`. Programs
in panes cannot request activation.

What another program has a say in is answered through a `Reply`: clipboard reads and writes,
notifications and URLs. A host answers at once or later, once, from any thread, and the answer wakes
the app. A reply dropped without an answer says that the host failed. A host decides how long it waits
for another program, and never waits in the call.

A mouse copy reports its [clipboard result](clipboard.md#confirming-a-mouse-copy) when the host replies.

A paste happens when the clipboard answers, in the widget that asked and only while that has the
focus. Keys typed meanwhile wait behind it, for five seconds at most. The app is told of the input
that pasted once, as if the clipboard had answered at once. Only a paste waits: what an app reads
itself through `ctx.clipboard()` fails.

An app asks through `ctx.host()`:

```rust
use tui_lipan::host::{Notification, ServiceResult};
use tui_lipan::prelude::*;

fn finished<C: Component>(
    ctx: &Context<C>,
    url_from_a_pane: &str,
    opened: Callback<ServiceResult>,
) -> ServiceResult {
    ctx.host().notify(&Notification::new("Build", "Finished"))?;
    ctx.host().for_pane().on_done(opened).open_url(url_from_a_pane)
}
```

`Ok` means the request was let through. What came of it goes to `on_done`.
`notify_clickable` also takes a callback for when the user clicks the notification. The host brings
the window forward first. A terminal never reports clicks.
`ctx.host().read_clipboard(..)` reads the clipboard on any host; `ctx.clipboard().read()` only where
the answer comes at once, as in a terminal. Use `read_clipboard_content` when you can use
files or images as well as text. It checks files first, then an image, then text.

`for_pane()` is for what a program in a pane wants: a link it printed, the title, bell or
notification it asked for, text it copies. `App::pane_policy` says what of that the host ever hears
of (URLs and the title by default, not notifications nor the bell), and
`ClipboardConfig::enable_osc52` whether panes may copy. URLs are `http`, `https` or `mailto` whoever
asks, and control characters never reach the host. A host does not check any of this again.

In a terminal, URLs open with the system's opener, the bell is BEL and a notification OSC 777.
`App::terminal_host_services` lets an app provide those services for its terminal frontend.
Use `for_pane().relay_clipboard` to relay an OSC 52 store to the outer terminal or host clipboard.
`RecordingHost` writes down what it is asked; `TestBackend` has one (`take_host_calls`).

A host has no terminal to hand to another program: `terminal_handoff` fails with
`ErrorKind::Unsupported`, and OSC 52 is not written.

Multi-window hosts implement `HostServices::supports_windows`, `open_window`, `focus_window`, and
`close_window` (terminals answer `ServiceError::Unsupported`). An app asks through
`ctx.host().open_window(WindowRequest::component(app, component, props).title("..."), on_opened)`
(or `WindowRequest::opaque(value)` for custom embedders; `.at_pointer()` opens it at the pointer
where the platform can place windows), then brings a window forward or closes it
with `ctx.host().focus_window(id)` / `ctx.host().close_window(id)`. Each OS window runs its own
`HostedApp` (type-erased via `BoxedHostedApp`); panes are always refused (`for_pane()`).

## Events

A `HostEvent` is something that happened to the host: a key, entered text, a paste, the pointer, a resize, focus,
a color scheme or palette, drag and drop, a request to close. The terminal readers translate what they read to
these, and the run loop sees nothing else of it.

- `Key` carries a [`KeyEvent`](events.md#keyevent): a key went down, repeats or came up. Fill in
  what the platform tells: the physical key, the text the key typed, which side each modifier is on
  and the lock states. Modifiers and lock keys have codes of their own, and every event carries the
  modifiers held.
- `Text` is what was entered without being one key's, such as what an input method commits or a
  key's text longer than `KeyText::CAPACITY`. It is
  typed into the focused `Input` or `TextArea` (in Vim, where that inserts) and reaches a pane's
  program as it is, never as a paste. No shortcut, key handler or `on_paste` sees it, and nothing else
  takes it. When a command chord is pending with `ChordMismatchPolicy::CancelOnly`, entered
  text cancels the chord and is consumed. Report what was entered as this or as keys, not both.
- `Preedit` is what an input method composes. The focused `Input`, `TextArea` or terminal pane
  shows it underlined at its caret, which moves to the start of the input method's cursor, and the
  caret area the host is told follows it. A cursor that spans text, the clause being converted,
  shows in the theme's text selection style. In an `Input` or `TextArea` the rest of the line moves
  right to make room; in a pane it covers the cells after the program's cursor, as terminals draw
  it. A blinking caret stays lit while it shows. It is never typed and never reaches a pane's program: the input
  method commits with `Text`, and empty preedit text clears it. A preedit belongs to the widget
  that had the focus. Losing window focus clears the composition. If a
  multiplexer sends committed text over the PTY instead, the native connection
  receives an empty preedit to clear the preview.
- A `HostPointer` is at a cell, and `sub_cell` is where in it, in pixels, when the host knows.
- `Scroll` is for a trackpad or a wheel finer than its notches. Pass on what the platform says,
  unrounded: the app adds it up for each axis, and starts over when it turns back or the target or
  the modifiers change, the pointer leaves or a whole notch comes. `ScrollDelta::Notches` (what winit
  calls lines) scrolls as `ScrollUp` does, scaled by `ScrollMultiplier::discrete` (or
  `scroll_wheel_multiplier`), once it comes to one, accumulating fractional line remainders when the
  discrete multiplier is non-integer. `ScrollDelta::Pixels` scales incoming pixel deltas by
  `ScrollMultiplier::precision` (default `1.0`) before converting to cells, scrolls one line for each
  cell height or column for each cell width, and tells a program in a pane that has the mouse of a
  notch for each line. Positive is up and left. A program is not told of horizontal scrolling. On
  multi-surface hosts (`max_surfaces > 1`), sub-cell pixel remainders in `ScrollView`, `List`,
  `DocumentView` and `TextArea` promote the inner viewport to a clipped surface whose `origin` moves
  by physical pixels without damaging cells, then smoothly settle onto the nearest cell boundary when
  input pauses.
- `FilesDropped` has no position, which most windows do not tell (`Component::on_files_dropped`). A
  host that knows sends `DragAndDrop` events for negotiation, or
  [`DirectDrop`](drag-and-drop.md#direct-drops) when it already handles negotiation.
- `CloseRequested` is the app's to answer (`Component::on_close_requested`). It quits by default; an
  editor asks to save first and quits later, or not at all.
- `SemanticAction` routes an assistive technology's request (activate, focus, edit or select text,
  adjust a range, expand/collapse, scroll) targeting a `SemanticNodeId` from
  `HostedApp::semantics()` back into the app as real input. The ID
  [follows the item](automation.md#items-that-move), so a request for a row that is gone does nothing
  and one for a row out of view reaches that row. Only call `HostedApp::semantics()` when
  accessibility is active.

## Frames

A `PresentationFrame` is what to show until the next one: surfaces back to front, the cursor, and
the background where no surface is. Pixel measures use the frame's `cell_size`.

A `Surface` is a layer of cells with an origin, a clip and an opacity. One surface holding the
whole frame is always valid. Its `cells` are a `CellGrid`, read in place:

```rust
use tui_lipan::host::{Damage, PresentationFrame};

fn draw(frame: &PresentationFrame<'_>) {
    for surface in &frame.surfaces {
        match surface.damage {
            Damage::Full => {
                for row in surface.cells.rows() {
                    for cell in row.filter(|cell| !cell.is_continuation()) {
                        let _ = (cell.symbol(), cell.width(), cell.fg(), cell.modifiers());
                    }
                }
            }
            Damage::Rows(rows) => {
                for damage in rows {
                    let cells = surface.cells.row(damage.row);
                    for cell in cells
                        .skip(usize::from(damage.columns.start))
                        .take(damage.columns.len())
                    {
                        let _ = cell.symbol();
                    }
                }
            }
        }
    }
}
```

- Colors are symbolic (`Reset`, named, indexed, RGB). Resolve them against the host's effective
  rendering palette, so a palette change is a repaint. When an app configures a concrete theme,
  `HostedApp` notifies the host through `HostServices::set_render_palette` (and clears it with
  `None` for symbolic themes like `Theme::ansi()`). Hosts keep their observed palette
  (`HostServices::palette`) separate from this rendering palette so OS appearance updates do not
  overwrite explicit app themes.
- `modifiers().underline` is the underline's shape and `underline_color()` its color. A terminal
  pane's shapes and colors arrive as its program asked for them.
- `hyperlink()` names the OSC 8 link of a pane's cell. Equal means the same link. Its destination
  was written by the program: show it, but let the app open it.
- `is_transparent()` is true for a cell of a surface above the first that nothing painted: draw
  nothing there, so what is below shows. A painted cell whose background is `Reset` is opaque and
  takes the frame's background, on any surface, unless `Surface::glass` names it. Cells of the
  first surface are never transparent.
- `Surface::glass` names the background of the cells that are see-through: an overlay with a
  translucent background, or with none, which takes the one below. Draw the backgrounds of the
  surfaces below under those cells, without their text, images or shadows, then `glass.color` at
  `glass.alpha` (mixed in encoded sRGB to match a terminal), then the cells' text. A host that skips
  this shows them in their own opaque background.
- Damage is relative to the last frame reported as presented. Drawing it over that frame gives the
  new one, and it never splits a wide glyph.
- On multi-surface hosts (`max_surfaces > 1`), an `Animated` subtree wrapping a `Terminal` pane
  while moving or resizing (`position_transition` / `size_transition`) can promote above surface
  `0` and below split overlays. A framed resize may use additional narrow surfaces for its moving
  right and bottom borders. Their origins and clips animate at physical-pixel granularity inside
  the workspace clip without repainting the terminal cells. The surface budget and painter order
  still determine whether the pane can promote. Descendant `Terminal::on_resize` callbacks are
  deferred until the motion settles so the PTY keeps its pre-motion size.
  Components can check `ctx.host_surface_limit()` to opt in when the host supports multiple
  surfaces and keep their usual layout transitions in a terminal.
- Trackpad pixel scrolling (`ScrollDelta::Pixels`) in `Terminal` scrollback promotes the terminal's
  viewport to a clipped surface with one row of overscan so sub-row motion moves by physical pixels
  without converting cells, while live output keeps rendering and mouse-tracking child programs
  continue receiving wheel bytes unless `Shift` is held.
- Overlays (`Modal`, `CommandPalette`, `Popover`, `Toast`) and `Theme::overlay_chrome` can opt in
  to host-drawn rounded corners and soft drop shadows via `OverlayChrome` (off by default);
  resolved pixel values are exposed on `Surface::corner_radius` and `Surface::shadow`, and ignored
  by terminal frontends. An overlay with a transparent root has no panel, so it gets neither. A modal with a spotlight can keep its own surface and chrome. The
  framework paints its backdrop on the base surface with the highlighted regions excluded,
  so the host sees no extra backdrop transform for that modal.

## Images

`surface.images` holds what to draw over the surface's cells, in order. Nothing in it depends on a
graphics protocol: terminal panes, `Image` widgets and [document previews](widgets/display.md#image-links-and-previews) are placed alike. Cells under an image hold
the text that is there without it.

```rust
use tui_lipan::host::{ImageScene, ImageSourceKey, ImageRevision, PixelRect};

fn draw_images(
    images: ImageScene<'_>,
    has: impl Fn(ImageSourceKey, ImageRevision) -> bool,
    mut upload: impl FnMut(ImageSourceKey, &[u8], usize),
    mut draw: impl FnMut(ImageSourceKey, PixelRect, PixelRect, &[PixelRect]),
) {
    for image in images.placements() {
        if !has(image.source, image.revision) {
            let Some(source) = images.source(image.source) else {
                continue;
            };
            let Some(pixels) = source.pixels() else {
                continue;
            };
            upload(image.source, pixels.data(), pixels.stride());
        }
        draw(
            image.source,
            image.source_rect,
            image.dest,
            images.region(image.visible),
        );
    }
}
```

- A live [terminal preview](widgets/terminal.md#terminal-low-level) can arrive as one image.
  Moving or scaling it reuses its source and revision until visible content, pane colors or
  host pixel density change.
- A `source` names one image for as long as it is shown, and its `revision` the pixels it has.
  A source that stops showing and comes back keeps its name, so a texture kept for it a while
  (an animation's frames, an image scrolled out and back) is drawn again without an upload.
- `ImageScene::source` gives an `ImageSource` the host may keep while it draws the image, to read
  the pixels again after losing its textures. Pixels are decoded once per source.
- Draw `source_rect` scaled into `dest`, clipped to the rectangles of `visible`. Overlays and
  whatever else was painted over the image are already taken out of them.
- `plane` is below or above the surface's text, both above cell backgrounds.
- What is drawn over an image can recolor it, as a modal's dimming backdrop does. The pixels stay
  the source's own: `recolored` names areas of `dest`, from `ImageScene::recoloring`, each with a
  recolor to apply before filtering. `ImageScene::recolor` gives its `RecolorTable`, which maps
  a pixel's color exactly as the cells over it map a background of that color: three 256-entry
  tables, or a cube of 64 levels a channel where the layers mix channels. Reuse an uploaded
  recolor table by its `RecolorKey` while a backdrop animates or the source pixels change.
- `images_changed` says whether any of this changed since the frame last presented. It is apart
  from the cells' damage.
- A pane's next picture, and an animated `Image` widget's next frame, come as a frame whose only
  change is its images: nothing is painted for them while they stay where they are.

The host owns GPU caching and eviction. Key textures by app, `ImageSourceKey`, and
`ImageRevision`. Upload again when a revision changes or its texture was evicted. Key uploaded
recolor tables by `RecolorKey` within the app and fetch a missing table from the current scene.
Keep GPU resources referenced by a retained surface or an in-flight submission until those uses
end. The host can evict unused entries to enforce its own budget and repopulate them from later
scenes. Retaining an `ImageSource` also retains its CPU-side data.

`TestBackend::present` paints frames like this without a runner, for tests and for trying a host
out.

## Presenting

A host answers each frame by its `generation`:

| `PresentOutcome` | Meaning |
|------------------|---------|
| `Presented` | The frame shows. Terminal presentation tokens in it are released |
| `NotPresented` | What was shown before still is. The changes stay part of the next frame |
| `Lost` | Nothing the host had can be relied on. The next frame is damaged in full |

A frame the host has yet to answer counts as `NotPresented` once it asks for the next one.
Only the in-flight generation accepts an acknowledgement, once.

After `NotPresented`, arrange to retry when the surface is drawable again, such as on the
next vblank, visibility change, or surface acquisition opportunity. Call `frame()` on that
occasion even if `advance()` returns `Wait::Idle` or `Wait::Until`. The app retains the
changes across that wait, and any newer changes can join the retry. If the surface's retained
contents were discarded, report `Lost` for the failed frame so the app requests a full frame.


## DevTools logs

Each hosted app collects its own DevTools logs from component callbacks and framework commands.
Use `App::devtools_config` to configure the app's panel. Logs from threads a host starts directly
can use the process-wide debug output via `TUI_LIPAN_DEBUG`.

## Accessibility

[Live MCP](automation.md#live-mcp) is an optional Unix runner transport.
Its allowlist only affects the control socket. A hosted app keeps its normal
accessibility tree and does not start a listener.

Hosts can call `HostedApp::semantics_with_windowed_tables()` to limit table
descendants to visible and active items. See [large tables](automation.md#large-tables)
for counts, identity, scrolling and default projection behavior.

A host can project `HostedApp::semantics()` to its accessibility API. Set `Element::semantic_name`
and `semantic_role` for custom controls. Use `semantic_hidden` for decorative or exiting elements
with no accessible action, and `DraggableTab::semantic_description` for a tab's status.
[`CustomWidget`](widgets/custom.md) supplies a single accessible node with
app-defined state. Its local drawing reaches the host through ordinary frame cells.

Refresh the projection when a presented frame changes the tree, and after `HostedApp::advance`
whenever `HostedApp::take_semantics_changed()` is `true`. An app's `Context::announce` changes
the tree without a frame. Its node is a live region with no bounds; expose it to assistive
technology rather than hiding it as an empty widget.

Window hosts can offer `HostServices::set_window_font` and `zoom_window`. The app queries
`supports_window_font` before using them. Font changes reply with the unavailable family
names so the app can report that it is using fallback. Hosts report new cell geometry with
`HostEvent::Resize` and can use `HostedApp::request_redraw` for changes that keep the grid
and cell dimensions intact.

Window hosts can also offer live window controls through `HostServices::set_background_opacity`
(`0.0..=1.0`, clamped by `HostHandle`, refusing non-finite values), `set_window_padding`
(logical pixels around the cell grid), and `set_fullscreen` (`WindowFullscreen::Enter`, `Exit`,
or `Toggle`). Apps call them through `ctx.host()`; panes are refused and terminal hosts answer
`ServiceError::Unsupported`.
