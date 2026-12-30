# Keybindings & keymap

This page covers the **`keymap.conf` file** (text widgets and global actions), **`TextArea` newline** configuration, and the public **`tui_lipan::input`** helpers for parsing, formatting, and matching shortcuts-including **multi-key chords**.

For how keyboard events flow through the component tree (`on_key`, bubbling), see [Keyboard bubbling](focus.md#keyboard-bubbling).
[Focus groups](focus.md#focus-groups) handle unmodified navigation keys after the focused
widget. When type-to-search requests a paste from a host, subsequent typing waits for the reply.
A [custom leaf](widgets/custom.md) defines its own bindings in `on_key`. Return
false for unhandled keys so shortcuts and focus traversal can continue.

---

## Table cell navigation

A [controlled grid](widgets/data.md#controlled-data-grid) uses Left and Right
for column navigation, Ctrl+Enter for header activation and Ctrl+Left or
Ctrl+Right for column resizing. These bindings require the corresponding
callbacks and a cursor column. Enter activates the selected cell.

## `keymap.conf` (text input & app actions)

Text widgets and global actions use the same shortcut syntax as `KeyBinding`. Load bindings from a file with `App::keymap_path`.

```rust
App::new()
    .keymap_path("/path/to/keymap.conf")  // Explicit path (highest priority)
```

Environment fallback: `TUI_LIPAN_KEYMAP=/path/to/keymap.conf`

Default path: `$XDG_CONFIG_HOME/tui-lipan/keymap.conf` (or `~/.config/tui-lipan/keymap.conf`)

**Format** - one action per line, `action = key1, key2`:

```
# Comments with #
copy = ctrl-c, super-c, ctrl-insert
paste = super-v, ctrl-shift-v
paste_selection = shift-insert
cut = ctrl-x, super-x, shift-delete
undo = ctrl-z, super-z
redo = ctrl-shift-z, ctrl-y
clear = ctrl-u
select_all = ctrl-a, super-a
move_left = left
select_word_right = shift-ctrl-right
delete_word_left = ctrl-backspace
insert_newline = enter
dismiss_overlay = esc
focus_next = tab
focus_prev = shift-tab
quit = ctrl-q, ctrl-c   # ctrl-c is lowest-priority fallback (skipped while editing text)
toggle_devtools = f12
inspect_widget = shift-f12
```

**Available actions:**

| Group | Actions |
|-------|---------|
| Clipboard | `copy`, `cut`, `paste`, `paste_from_selection` (also `paste_selection`), `copy_image`, `paste_image` |
| History | `undo`, `redo` |
| Movement | `move_left`, `move_right`, `move_up`, `move_down`, `move_home`, `move_end`, `move_word_left`, `move_word_right`, `move_visual_line_home`, `move_visual_line_end`, `move_buffer_home`, `move_buffer_end` |
| Selection | `select_all`, `select_left`, `select_right`, `select_up`, `select_down`, `select_home`, `select_end`, `select_word_left`, `select_word_right`, `select_visual_line_home`, `select_visual_line_end`, `select_buffer_home`, `select_buffer_end` |
| Editing | `backspace`, `delete`, `delete_word_left`, `delete_word_right`, `delete_to_line_start`, `delete_to_line_end`, `delete_line`, `clear`, `insert_newline` |
| App | `quit`, `dismiss_overlay`, `focus_next`, `focus_prev`, `toggle_devtools`, `inspect_widget` |

Every action can also be bound from Rust with `FrameworkKeymap::bind(FrameworkAction::…, bindings)`.
`FrameworkAction::ALL` lists them, `name()` gives the canonical name above (`select_all`), and
`FrameworkAction::from_name` or `str::parse` read a name or alias back, ignoring case and `-`/`_`.
An app with its own keymap file can accept editing keys there and pass them on through
`FrameworkKeymap`.
Binding an action replaces all of its default keys, so list any it should keep, for example
`"ctrl-w, ctrl-backspace, alt-backspace"` for `DeleteWordLeft`. A Rust binding takes its key away from
any default or keymap-file binding (except fallback `quit` on plain `ctrl-c`, which yields to
higher-priority bindings such as `copy`), so binding `ctrl-c` to another action also stops `Ctrl+C`
from copying and quitting. When two Rust bindings share a key the later `bind` wins.

The text-widget `clear` action also accepts `clear-text` and `clear-input`
aliases. It has no default binding; users or apps opt in, for example
`clear = ctrl-u` or `clear = ctrl-c`. Clear performs an internal replace edit
and emits the normal text edit/change callbacks.

These actions have no default binding, and apply to every `Input` and `TextArea` in the app,
including the filter inside a `SearchPalette`. A `key_interceptor` still runs first, so a widget can
keep a key for itself.

| Action | Behavior |
|--------|----------|
| `delete_to_line_start` | `hello\|world` becomes `\|world`. Does nothing at the start of a line. |
| `delete_to_line_end` | `hello\|world` becomes `hello\|`. Does nothing at the end of a line. |
| `delete_line` | Removes the current line and its line break; in an `Input`, the whole value. |
| `move_visual_line_home`, `move_visual_line_end` | Move to the edge of the wrapped row, or of the line where text does not wrap. The end is after the row's last character, which is the same text position as the start of the next row, so the caret draws there. Repeating the action stays put. |
| `select_visual_line_home`, `select_visual_line_end` | Extend the selection to the same edges. |
| `move_buffer_home`, `move_buffer_end` | Move to the start or end of all the text. |
| `select_buffer_home`, `select_buffer_end` | Extend the selection to the same edges. |

The three delete actions remove only the selection when there is one, and are undoable. Consecutive
backward deletes (`backspace`, `delete_word_left`, `delete_to_line_start`) undo as one step.

In a Vim-enabled `TextArea` these actions apply in Insert mode. Normal and Visual modes keep their
own commands.

The movement and selection actions also move the caret of a focused
[read-only `TextArea`](widgets/input.md#read-only-text), after `on_key` and app commands.

A chord can run any movement, selection, editing, or history action on the focused `Input` or
`TextArea`, for example `delete_to_line_start = ctrl-x u`. The key that completes the chord is never
typed and never reaches `key_interceptor` or `on_key`. Besides these, chords also run `quit` and
`dismiss_overlay`; a chord for a clipboard, focus, or DevTools action does nothing.

`toggle_devtools` is available when the `devtools` feature is enabled. `F12` is the default binding, but you can remap or unbind it in `keymap.conf`. `inspect_widget` (`Shift+F12`) opens the panel's [Inspect tab](perf.md#inspect-a-widget-and-its-input) and starts picking a widget; it also works while a modal is open. App code can also control the panel directly with `ctx.show_devtools()`, `ctx.hide_devtools()`, and `ctx.toggle_devtools()`.

Clipboard actions are performable: copy/cut only consume when the action can run on a selection, and paste only consumes when the focused widget can accept it. Copy shortcuts such as `Ctrl+C` and `Ctrl+Insert` also copy active mouse selections from Input, TextArea, DocumentView, and Terminal even when those widgets are not focusable. The focused widget's own selection comes first, and a focused Terminal ignores selections in other widgets; if its own selection does not handle the shortcut, the key continues through the configured `TerminalKeyPolicy`. See [Clipboard](clipboard.md). Cut shortcuts such as `Ctrl+X` cut editable Input/TextArea selections.

With [multiple cursors](text-editing.md#folding-and-multiple-cursors), arrows,
word movement, Home and End move the whole set. Hold Shift to extend each
selection. Apps choose a shortcut for `TextEditor::select_next_occurrence`.
The `code_editor` example uses F4.

The `TextArea` Code preset handles Tab and Shift+Tab for indentation.
An explicit `line_comment` marker enables Ctrl+/. These widget shortcuts
follow the key interceptor. See [editor commands](text-editing.md#logical-lines-and-positions).

For `TextArea`, a matching widget-level single-key clear binding takes
precedence over keymap clipboard bindings for the same key. `key_interceptor`
still runs first and can consume the key before clear handling.

`TextArea::vim_motions(true)` is not loaded from `keymap.conf`. It is a
per-widget modal editing option that starts in Normal mode and has its own Vim
grammar for motions, WORD motions (`W`, `B`, `E`) over non-whitespace runs,
operators (`d`, `y`, `c`), registers, search, marks, Visual/VisualLine
selections, and repeat (`.`). Use `TextArea::vim_keymap(...)`
with `TextAreaVimKeymap` when a widget needs aliases to canonical Vim command
characters. Vim undo/redo uses Normal `u` and `ctrl+r`; `Ctrl+Z` and `Ctrl+Y`
are not the Vim-mode undo/redo path and do not mutate Vim-enabled TextAreas. In
Visual modes, supported Vim motions update the cursor while preserving the visual
anchor so selection remains widget-owned and is not a keymap action. `V` enters
linewise Visual selection, which selects whole logical lines rather than wrapped
visual rows; the emitted cursor/anchor still span full lines while the terminal
caret stays on the active selected line. Mouse-created TextArea selections
(double/triple click or drag) enter Visual mode automatically. The existing
precedence is preserved: clipboard handling still runs before the Vim layer,
`key_interceptor` can consume keys before built-in TextArea handling, and matching
TextArea clear bindings continue to win before motion/default editing dispatch.
Mutating clipboard operations and clear bindings exit Visual or VisualLine mode
after they update the selection/text state.
Pending `/` and `?` searches render a bottom search bar inside the focused
TextArea, move the cursor into that bar while typing, right-align the current
match count, underline visible matches, and give the active target a distinct
background highlight. After `Enter`, the bottom bar disappears and the
`[current/total]` count is mirrored after the text on the visible row containing
the current match. The stored query stays highlighted and repeats with `n` / `N`.
Normal `Esc` hides the visible search feedback without forgetting the stored
query, so `n` / `N` can repeat and show it again.

For `DocumentView`, shared selections (`shared_selection_id`) copy as one concatenated payload per shared group within the same `ScrollView`.

Use `none` to unbind a key:

```
quit = none
focus_next = none
focus_prev = none
```

By default `quit` binds `Ctrl+Q` as a normal framework shortcut and `Ctrl+C` as a lowest-priority
fallback. Single-step plain `ctrl-c` bound to `quit` always runs in fallback mode regardless of
where it is configured (built-in defaults, `keymap.conf`, `FrameworkKeymap::bind`, or
`App::global_quit(Some(...))`): it only quits after copy (when a selection exists), the focused
widget (including an embedded `Terminal` forwarding `Ctrl+C` to its child per `TerminalKeyPolicy`),
component `on_key` bubbling, app command shortcuts, and normal framework bindings all decline it,
and it never fires while a text-editing widget (`Input`, `TextArea`, or `HexArea`, including
read-only instances and composites built on `Input` such as `ComboBox`, `SearchPalette`, and
`CommandPalette`) has focus — in those widgets an unhandled `Ctrl+C` still bubbles to `on_key` and
app commands and otherwise remains unhandled. Fallback `ctrl-c` also does not displace performable
`copy` on `Ctrl+C`. Every other key bound to `quit` — including `ctrl-q`, modified variants such as
`ctrl-shift-c`, and chords such as `ctrl-c x` — runs as a normal framework shortcut and still quits
from focused editors. Setting `quit = none` in `keymap.conf` or calling `App::global_quit(None)` /
`FrameworkKeymap::default().unbind(FrameworkAction::Quit)` disables both `Ctrl+Q` and fallback
`Ctrl+C`; rebinding `quit` replaces both defaults with your explicit bindings.

To remap focus traversal instead of disabling it:

```
focus_next = ctrl-j
focus_prev = ctrl-k
```

Shift+Tab is normalized to the terminal's reverse-Tab event automatically.

Under `FocusPolicy::Manual`, framework `focus_next` / `focus_prev` traversal is skipped and the
key remains available to widget, command, or component handling. Capturing overlays still cycle
their trapped focus, and explicit `ctx.focus_next()` / `ctx.focus_prev()` calls still work.

See [shortcut syntax](#shortcut-syntax) for modifier aliases and key names.

### Built-in keymap matching

Entries are parsed with the same **`KeyBinding` rules** as the public API, including chord syntax. The bundled keymap runtime drives built-in actions from both single-step bindings and multi-step chords such as `ctrl+x b`.

When a key is a pending chord prefix, the runner consumes that prefix before focused-widget dispatch. If the following key completes the chord, the runner consumes it too and the mapped built-in action runs, within the limits listed above, even if that key is otherwise a copy or cut shortcut. If the following key does not complete the chord, the matcher resets and tries that key as a fresh keypress, so it can still trigger a single-step keymap action or fall through to normal widget handling. There is no chord timeout. A chord prefix also claims a copy or cut key: with `ctrl-c x` bound, `Ctrl+C` waits for the next key instead of copying.

### Layered dispatch (Rust API)

Explicit Rust configuration wins over file and environment keymaps:

1. Rust `FrameworkKeymap`
   - `App::framework_keymap(...)` / `App::global_quit(None)` at startup
   - `Context::set_framework_keymap(...)` replaces the Rust overlay at runtime
2. `App::keymap_path(...)` (app file)
3. `TUI_LIPAN_KEYMAP` / default user keymap (when `UserKeymapPolicy::Enabled`)
4. Built-in defaults

`ctx.set_framework_keymap(keymap)` replaces the complete Rust `FrameworkKeymap` overlay rather than merging with the previous one. Rebuilding uses the `keymap.conf` snapshot loaded at startup (it does not re-read `keymap.conf` from disk), so removing a Rust override reveals the file or built-in binding underneath, and replacing the map cancels any pending framework chord while leaving pending `CommandRegistry` chords untouched.

Policy builders on `App`:

```rust
use tui_lipan::{
    ChordMismatchPolicy, CommandConflictPolicy, FrameworkAction, FrameworkKeymap,
    KeyDispatchPolicy, TerminalKeyPolicy, UserKeymapPolicy,
};

App::new()
    .framework_keymap(FrameworkKeymap::default().unbind(FrameworkAction::Quit))
    .global_quit(None) // sugar for unbinding quit
    .user_keymap_policy(UserKeymapPolicy::Disabled)
    .key_dispatch_policy(KeyDispatchPolicy::AppCommandsFirst)
    .terminal_key_policy(TerminalKeyPolicy::AppCommandsThenTerminal)
    .command_conflict_policy(CommandConflictPolicy::HighestPriority)
    .chord_mismatch_policy(ChordMismatchPolicy::ForwardPrefixAndCurrent)
```

Register executable shortcuts with `CommandEntry::builder(id).shortcut(binding)` or
`.shortcuts(bindings)`. [CommandPalette](widgets/overlays.md#commandpalette) and
[Button::command](widgets/input.md#button) display their keycap labels, omitting
disabled or shadowed bindings. Single-key conflicts use
`CommandConflictPolicy::FirstRegistered` (default) or `HighestPriority`.
A chord prefix defers a competing single key. Identical chords use the first
registered completion. These hints describe registry dispatch. A focused editor
or an earlier dispatch layer can still consume the key.

For entries with no executable shortcuts, `keybinding_hint` supplies display text
only. This is useful for actions handled by the framework keymap. Rebuild the view
after changing commands to refresh labels and availability.

Holding a shortcut runs its command again on every key auto-repeat. `CommandBuilder::repeatable(false)` runs the command once per press and consumes the repeats, which suits commands that step through a list, such as moving focus. The repeats of a held key belong to the command its press ran, chords included, and never reach another widget, terminal, or command; after focus moves they run the command only where app commands still dispatch, so not in a `TerminalOnly` terminal. Terminals report repeats only through the Kitty keyboard protocol; elsewhere each repeat arrives as a new press. Tests send one with `TestBackend::send_key_repeat`.

See [`focus.md`](focus.md) for the full keyboard dispatch order and [`widgets/terminal.md`](widgets/terminal.md) for terminal-focused policies.

---

## `KeyBinding` / `KeyBindings` parsing

- **`KeyBinding`**: one shortcut, optionally a **chord** (sequence of key steps).
  - **Whitespace** separates steps: `ctrl+x b` → Ctrl+X, then `b`.
  - Each step is a single **combination** (`ctrl-shift-up`, `super-c`, …).
- **`KeyBindings`**: **alternatives** for the same logical shortcut.
  - For a single key without modifiers, use `KeyBindings::from(KeyCode::Up)`.
  - **Comma** separates alternatives: `ctrl+d, ctrl+q` → either binding.

So `ctrl+x b, ctrl+q` means: *(Ctrl+X then B)* **or** *Ctrl+Q*.

### Shortcut syntax

Native and web builds parse and match the same shortcuts. Within a step, use `-` or
`+` between modifiers and the key. For example, `ctrl+c` and `ctrl-c` are equivalent.

- `control` means `ctrl`, and `option` means `alt`. The aliases `cmd`, `command`, `meta`,
  `win` and `windows` all mean `super`. For hosts that report separate Hyper and
  Meta modifiers, use `hyper` and `metakey`. All modifiers must match exactly.
- A character key is a single Unicode scalar, as in `ctrl-ł`. ASCII letters ignore
  case. Write `shift` explicitly to require it. Use `space` for the space bar.
- Use `minus` or `hyphen` for `-`, `plus` for `+`, and `comma` for `,` in a list of
  alternatives. Literal `-`, `+`, `ctrl--` and `ctrl-+` also work.
  Use `semicolon` for `;` in an [action script](testing.md#action-scripts).
- Named keys include `delete` (`del`), `insert` (`ins`), `pageup` (`page-up`),
  `pagedown` (`page-down`), `backtab` (`shift-tab`) and `f1` through `f35`.
  Unknown names such as `ctrl-foo` return `KeyBindingParseError`.
- `wheelup`, `wheeldown`, `wheelleft` and `wheelright` are notches of the wheel. `mousemiddle`
  (`wheel-click`), `mouseback`, `mouseforward`, `mouse10` and `mouse11` are presses of a mouse
  button. Each also takes a separator, as in `alt-wheel-up`. See [Mouse shortcuts](#mouse-shortcuts).
- A step can describe up to three simultaneous keys, such as `a-b`. A single
  `KeyEvent` cannot represent them. To bind a sequence, separate the steps
  with spaces, as in `a b`.

### Mouse shortcuts

A command shortcut can be mouse input, alone, with modifiers or as a step of a chord:

```rust
CommandEntry::builder("app.next_tab")
    .label("Next tab")
    .shortcuts("ctrl-tab, alt-wheeldown, mouseforward".parse()?)
```

- Bound input runs its command wherever the pointer is, before widgets and terminal programs see
  it. A plain `wheelup` therefore stops everything from scrolling up, so give the wheel a modifier.
  Input without a binding works as before.
- Commands run where keyboard shortcuts would: not while a modal with nothing focused is open, nor
  over a focused terminal that takes every key. One that only sees keys first, as with
  `TerminalKeyPolicy::TerminalFirst`, still leaves bound mouse input to the app.
- Each notch runs the command once. A trackpad that reports pixels runs it once per three lines.
  Terminals that turn a trackpad into wheel notches decide themselves how many to send.
- A press runs the command, and its drag and release go nowhere else.
- The left and right buttons act on what is under the pointer and cannot be bound.
- Only `CommandRegistry` shortcuts and `ChordMatcher` take mouse input. Actions in `keymap.conf`
  and widget key bindings stay with the keyboard.

What arrives depends on the terminal. Many keep the wheel with Shift for selecting or
scrolling, few report Super, and some use the side buttons themselves. Side and extra buttons are not
reported in a Windows console.

### Matching

- **`KeyBinding::matches_sequence(&[KeyEvent])`** - true when the slice length equals the binding’s step count and each event matches the corresponding step (same normalization as the keymap: legacy raw ctrl characters, BackTab, etc.).
- **`KeyBinding::is_chord()`** / **`step_count()`** - inspect parsed chords.
- **`KeyBinding::prefix(n)`** / **`starts_with(&prefix)`** - the first `n` steps of a chord, and
  whether a binding begins with another. A which-key panel lists the commands whose shortcuts start
  with [`Context::command_chord_prefix`](components.md#deferring-chord-chrome).
- There is **no** `KeyBinding::matches(&KeyEvent)` on a single event; use `matches_sequence(&[key])` for a one-step binding, or **`ChordMatcher`** (below) when several keys must be accumulated.

### `ChordMatcher` (stateful chords)

`ChordMatcher<T>` holds a list of `(KeyBinding, T)` and implements incremental matching across key events: `feed(&KeyEvent) -> ChordResult<&T>`.

- **`ChordResult::Matched`** - a full binding matched.
- **`ChordResult::Pending`** - prefix of at least one chord; more keys needed.
- **`ChordResult::None`** - no match (after reset behavior for failed continuations).

`feed` retries a key that continues no pending chord as the start of a new one. `continue_chord(&KeyEvent)` only continues: a key that continues nothing returns `None` and resets the matcher, so the caller can send it elsewhere, such as to a focused widget. App command chords work this way, so a mismatching key goes through the [`ChordMismatchPolicy`](enums.md#chordmismatchpolicy) and never opens an unrelated chord.

`feed_mouse(&MouseEvent)` does the same for mouse input, except that input no binding takes leaves a pending chord waiting. A `MouseEvent` never carries a horizontal wheel, so `wheelleft` and `wheelright` match only as shortcuts of registered commands.

If one key is both a full single-step binding and a prefix of a longer chord, the matcher stays **pending** until the next key disambiguates. `pending_prefix()` returns the keys accepted so far while it is pending.

Re-exported from the crate root (`tui_lipan::{ChordMatcher, ChordResult}`) and `tui_lipan::input`.

### Three string forms

A `KeyBinding` has three string forms, each with one job. None of them affects parsing, equality,
or matching.

| Form | Method | Example (`super-shift-p`) | Use it for |
| --- | --- | --- | --- |
| Label | `label()`, `Display` | `Super+Shift+P` | Text shown to people |
| Source | `to_source()` | `super-shift-p` | Text written back to a config file |
| Canonical | `canonical()` | `Super+Shift+P` | Identity and debugging |

For a separately reported Meta modifier, `metakey-x` has the label `Meta+X` and
the canonical form `MetaKey+X`. This keeps it distinct from `meta-x`, an alias
for `super-x`. Use `to_source()` when composing a chord from existing bindings.

```rust
use std::str::FromStr;
use tui_lipan::input::{
    KeyBinding,
    KeyBindings,
    format_binding,
    format_binding_lowercase,
    format_bindings,
    format_bindings_lowercase,
};

let one = KeyBinding::from_str("cmd+p")?;
assert_eq!(one.to_string(), "Super+P");
assert_eq!(one.to_source(), "super-p");

let many = KeyBindings::from_str("ctrl+d, ctrl+q")?;
assert_eq!(many.to_string(), "Ctrl+D / Ctrl+Q");
assert_eq!(many.to_source(), "ctrl-d, ctrl-q");

let chord = KeyBinding::from_str("ctrl+x b")?;
assert!(chord.is_chord());
assert_eq!(chord.to_string(), "Ctrl+X b");
assert_eq!(chord.canonical(), "Ctrl+X B");

assert_eq!(format_binding("control-shift-up")?, "Ctrl+Shift+Up");
assert_eq!(format_binding("shift-m")?, "M");
assert_eq!(format_bindings("?, shift-/, ctrl-shift-3")?, "? / Ctrl+Shift+3");
assert_eq!(format_binding_lowercase("Esc")?, "esc");
assert_eq!(format_bindings_lowercase("ctrl+d, super+q")?, "ctrl+d / super+q");
```

#### Labels

`label()` writes keycap notation:

- A printable key with any modifier other than Shift is a keycap chord. Every modifier is written out,
  ASCII letters are uppercase, and case carries no meaning: `Ctrl+A`, `Ctrl+Shift+A`, `Ctrl+Shift+/`.
- A printable key on its own shows the character it types. Shifted keys use the US
  layout (`shift-s` → `S`, `shift-/` → `?`). When that layout has no mapping,
  the label keeps Shift explicit (`shift-ł` → `Shift+ł`).
- A named key always writes its modifiers out: `Tab`, `Shift+Tab`, `Ctrl+Shift+Left`.

Chord steps are separated by spaces (`Ctrl+X b`). `KeyBindings::label()` joins alternatives with
` / ` and drops repeats, so `?, shift-/` shows one `?`. The command palette shows shortcut hints in
this notation.

`KeyMods::label()` writes held modifiers in the same order (`Ctrl+Shift`), so a shortcut recorder
can show `Ctrl+Shift+` while keys are held and `Ctrl+Shift+A` once one is pressed, without the
modifiers moving.

Labels say `Alt` and `Super` on every system by default. To show `Option` and `Cmd` on macOS, choose
the native names once before starting the app:

```rust
use tui_lipan::{ModifierNames, set_modifier_names};

set_modifier_names(ModifierNames::native());
```

This applies to every label in the process, including command palette hints. Parsing, matching,
`canonical()` and `to_source()` do not change. An app running over SSH uses the names of the system
it runs on.

#### Source spelling

For parsed bindings, `to_source()` always parses back to an equal binding. Its format
stays stable across display changes. It writes modifiers in the order `ctrl`, `alt`,
`super`, `hyper`, `metakey`, `shift`, joined to the key with `-`. Keys use lowercase names (`enter`, `pageup`, `f5`, `space`),
and the `-`, `+`, and `,` keys are `minus`, `plus`, and `comma`. Chord steps are separated by
spaces. `KeyBindings::to_source()` joins alternatives with `, `, so a comma key inside a list of
alternatives must be written `comma`.

### Recording and checking bindings

See the [keyboard workspace](../examples/keyboard_workspace.rs) for a visible
`KeyCapture` recorder that declines Escape to dismiss its modal. It also shows
how to bind an unhandled key to `ctx.toast().activate_latest()` without reserving
a framework shortcut. During a [keyboard drag](widgets/input.md#dragsource),
plain Escape cancels the move before overlay dismissal.

`KeyBinding::from_key_event(event)` builds the one-step binding an event stands for. Modifiers come
only from what the event reports: a character's case never implies Shift, because Caps Lock
produces capitals without it and legacy terminal encodings cannot report Shift alongside Ctrl.
`Char('A')` with Ctrl alone records as `ctrl-a`. Raw control characters become their Ctrl chord,
and `BackTab` becomes `shift-tab`, exactly as `matches_sequence` treats the same events.

`KeyBinding::from_mouse_event(&event)` does the same for a wheel notch or a press of a button that
can be bound, and returns `None` for other mouse events. A focused `KeyCapture` with
[`on_mouse_binding`](widgets/input.md#keycapture) records them wherever the pointer is, and the
horizontal wheel too.

`KeyBinding::conflicts_with(&other)` is true when one binding would fire before the other could
finish: they are equal, or one's steps start the other's (`ctrl+x` and `ctrl+x b`). Run it before
assigning a binding to a second command.

```rust
use std::str::FromStr;
use tui_lipan::input::KeyBinding;
use tui_lipan::prelude::{KeyCode, KeyEvent, KeyMods};

let recorded = KeyBinding::from_key_event(KeyEvent::new(KeyCode::Char('A'), KeyMods::CTRL));
assert_eq!(recorded.to_source(), "ctrl-a");
assert!(recorded.conflicts_with(&KeyBinding::from_str("ctrl-a x")?));
```

### Expanding a binding into key events

`KeyBinding::key_events()` turns a parsed binding into one `KeyEvent` per chord step,
for callers that need to *replay* a binding rather than match it - forwarding a shortcut
into an embedded terminal, driving a headless test, or scripting input.

```rust
use std::str::FromStr;
use tui_lipan::input::KeyBinding;

let events = KeyBinding::from_str("ctrl-x b")?.key_events()?;
assert_eq!(events.len(), 2); // one per chord step
```

`shift-tab` expands to `KeyCode::BackTab` with the shift modifier cleared, since
`BackTab` already encodes it. Other modifiers stay in place, so `ctrl-shift-tab` expands
to `BackTab` with Ctrl held and matches both that event and `Tab` with Ctrl and Shift held.

Shifted printable bindings use a US layout for replay. For example, `alt-shift-/`
expands to `Char('?')` with `/` as the unshifted key.

Bindings that cannot be expressed as discrete events fail with `KeyEventExpansionError`:
`MultiKeyCombination` for steps pressing several key codes at once (such as `a-b`), and
`UnsupportedKeyCode` for mouse input and recorded keys outside shortcut dispatch, such as media keys. This is separate from
`KeyBindingParseError` - the binding parsed fine, it just cannot be replayed.

---

## Diagram navigation

[Diagram navigation](widgets/diagrams.md#keyboard-navigation) uses one tab stop per
interactive diagram. Arrows move its cursor, Home and End jump to the endpoints,
and Enter or Space activates the cursor. In sequences PageUp and PageDown also
visit annotations.

## Dropdown navigation

With rich options, pressing a letter or digit in Select moves to the next
enabled label with that initial. An open popup only moves the highlight.
Navigation bindings take precedence. In an open ComboBox, plain Home and End
jump to the first and last enabled result. Modified keys stay with the editor.

In a `ComboBox`, plain `Up` and `Down` move the result highlight and leave the
query cursor in place. `Shift+Up` and `Shift+Down` still select text to the start
and end of the query.

An open [Select](widgets/input.md#select) or [ComboBox](widgets/input.md#combobox)
pages through visible options with `PageUp` and `PageDown`. Consecutive pages overlap
by one item when possible. A closed `Select` pages by its configured option capacity,
excluding the border and padding. Explicit non-pixel heights retain a five-item step
while closed. `ComboBox` leaves page keys unhandled while closed.

## TextArea newline and Tab keys

Configure Enter behavior for `TextArea` only (does not affect single-line `Input`):

```rust
App::new()
    .text_area_newline_binding(TextAreaNewlineBinding::Enter)        // default
    // or:
    .text_area_newline_binding(TextAreaNewlineBinding::ShiftEnter)
    .text_area_newline_binding(TextAreaNewlineBinding::EnterOrShiftEnter)
```

Per-widget override (takes priority over app setting):

```rust
TextArea::new(value).newline_binding(TextAreaNewlineBinding::ShiftEnter)
```

`TextArea::tab_display_width(width)` controls the visual width of inserted literal tab characters.
It was renamed from `tab_stop`; `.tab_stop(bool)` now consistently means focus-ring membership on
focusable widgets.

## Focused tabs and section headers

Enable `focusable(true)` on [tab strips](widgets/tabs.md) or
[accordion headers](widgets/overlays.md#accordion).

| Keys | Request |
|---|---|
| Left / Right / Home / End | Select the previous, next, first or last enabled document |
| Ctrl+W or Delete | Close the current closeable draggable tab |
| Shift+Left / Shift+Right | Move one place within a draggable run |
| Alt+1 through Alt+9 | Invoke a numbered action in strip order |
| Enter / Space | Toggle the focused accordion header |

A draggable bar's `on_key` may intercept close, move and action shortcuts.
