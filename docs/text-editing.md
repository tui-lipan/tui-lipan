# Text Editing

`TextEditor` and `TextInput` are the text buffer models that power `TextArea` and `Input` widgets respectively. They manage cursor position, selection, undo/redo history, and keystroke handling. Use them in component state to maintain editing context across renders.

```rust
use tui_lipan::prelude::*;
```

To confirm mouse selection copies, see [Confirming a mouse copy](clipboard.md#confirming-a-mouse-copy).

## TextEditor (multi-line)

A multi-line text editor with selection support. The cursor is stored as a byte index into the UTF-8 string and is always kept on a character boundary. Selection is represented by an optional anchor position.

```rust
let mut editor = TextEditor::new("Hello\nWorld");
// Cursor starts at position 0 (beginning of text)

// Also available via Default
let editor = TextEditor::default(); // empty text, cursor at 0
```

To show changes against a saved revision, keep a
[`DiffDocument` alongside the editor](widgets/input.md#live-diffs-in-an-editor)
with the `diff-view` feature. Send the document byte edits when available
or use `doc.update(editor.text())` after the text changes.

### Accessors

| Method | Returns | Description |
|--------|---------|-------------|
| `text()` | `&str` | Current text content |
| `cursor()` | `usize` | Cursor byte position |
| `anchor()` | `Option<usize>` | Selection anchor (if active) |
| `selection()` | `Option<(usize, usize)>` | Ordered `(start, end)` range if selection exists |
| `selected_text()` | `Option<&str>` | Text within the selection |

### Editing

| Method | Description |
|--------|-------------|
| `insert_char(ch)` | Insert a character at cursor (replaces selection if active) |
| `insert_str(s)` | Insert a string at cursor (replaces selection if active) |
| `backspace()` | Delete character before cursor or delete selection |
| `delete()` | Delete character after cursor or delete selection |
| `delete_word_left()` | Delete word before cursor |
| `delete_word_right()` | Delete word after cursor |
| `delete_to_line_start()` | Delete from the start of the current line to the cursor (or delete selection) |
| `delete_to_line_end()` | Delete from the cursor to the end of the current line (or delete selection) |
| `delete_line()` | Delete the current line and its line break (or delete selection) |
| `clear()` | Clear the full buffer as an undoable replace edit; returns `true` when text, cursor, or selection changed |

### Cursor movement

| Method | Description |
|--------|-------------|
| `move_left()` / `move_right()` | Move cursor by one character, clears selection |
| `move_up()` / `move_down()` | Move cursor by one line (grapheme-column aware) |
| `move_word_left()` / `move_word_right()` | Move cursor by one word |
| `move_home()` / `move_end()` | Move to start/end of **current line** |
| `move_buffer_home()` / `move_buffer_end()` | Move to start/end of **all text** |

### Selection

| Method | Description |
|--------|-------------|
| `select_left()` / `select_right()` | Extend selection by one character |
| `select_up()` / `select_down()` | Extend selection by one line |
| `select_word_left()` / `select_word_right()` | Extend selection by one word |
| `select_home()` / `select_end()` | Extend selection to start/end of current line |
| `select_buffer_home()` / `select_buffer_end()` | Extend selection to start/end of all text |
| `select_all()` | Select all text |
| `clear_selection()` | Remove selection (keep cursor position) |

### Sync and setters

| Method | Description |
|--------|-------------|
| `set_text(s)` | Replace entire text content (clears history) |
| `set_cursor(pos)` | Set cursor position (clears selection) |
| `set_cursor_keep_anchor(pos)` | Set cursor position (preserves anchor for selection) |
| `set_anchor(pos)` | Set anchor position directly |

### Undo / Redo

`TextEditor` keeps up to 1,000 undo groups. Typing a word and its trailing spaces
forms one group. Newlines and selection replacements start separate groups.
Consecutive backspaces or forward deletes can also merge. A new edit after
`undo()` discards the redo branch. Cloned editors have independent undo and
redo positions and share stored edits until a change requires a copy.

`clear()` is recorded as a replace edit, so `undo()` restores the previous text,
cursor, and selection.

| Method | Description |
|--------|-------------|
| `can_undo()` | Whether undo is available |
| `can_redo()` | Whether redo is available |
| `undo()` | Undo last edit group |
| `redo()` | Redo last undone edit group |
| `clear_history()` | Clear all undo/redo history |

### Keystroke handling

`handle_key` processes a `KeyEvent` using the default keymap and returns whether the editor state changed:

```rust
let changed = editor.handle_key(key_event);
if changed {
    // editor state was modified
}
```

Supported keys include character insertion, arrow keys, word movement (`Ctrl+Left/Right`), `Home`/`End`, `Backspace`/`Delete`, word deletion (`Ctrl+Backspace`/`Ctrl+Delete`), `Enter` (newline), and undo/redo (`Ctrl+Z`/`Ctrl+Shift+Z`).

`handle_key` uses the default keymap, which leaves the line-deletion and buffer actions unbound. Call their methods directly, or bind the actions for the widgets through [`keymap.conf` or `FrameworkKeymap`](keybindings.md).

Clipboard operations (copy/cut/paste) are handled at the widget layer, not by `handle_key`.
`TextEditor` itself remains plain and keymap-driven; opt-in Vim motions are a
`TextArea` widget-layer behavior enabled with `TextArea::vim_motions(true)`,
including Visual-mode cursor/anchor updates for selections.

---

## TextInput (single-line)

A single-line text input model. Same selection and undo/redo model as `TextEditor`, but constrains input to a single line.

```rust
let mut input = TextInput::new("initial value");
// Cursor starts at end of text (unlike TextEditor which starts at 0)

let input = TextInput::default(); // empty text, cursor at 0
```

### Differences from TextEditor

| Behavior | TextInput | TextEditor |
|----------|-----------|------------|
| Initial cursor | End of text | Start of text |
| Newlines | Replaced with space on insert | Preserved |
| `Home` / `End` | Move to start/end of **entire string** | Move to start/end of **current line** |
| Vertical movement | Not supported | `move_up` / `move_down` |

### Additional methods

| Method | Description |
|--------|-------------|
| `clear()` | Clear all text content |
| `delete_to_start()` | Delete from cursor to start of text (or delete selection); the keymap's `delete_to_line_start` action runs this |
| `delete_to_end()` | Delete from cursor to end of text (or delete selection); the keymap's `delete_to_line_end` action runs this |

All methods from `TextEditor` (accessors, cursor movement, selection, undo/redo) are available on `TextInput` as well, except for vertical movement methods.

---

## Integration with widgets

For typical forms and editors, pass a plain `String` to `Input::new(value)` or `TextArea::new(value)` and update it in `on_change` — the runtime preserves cursor position and selection across rerenders and moves the cursor to the end when the value is replaced externally.

Store a `TextEditor` or `TextInput` in component state and use `TextArea::bound` / `Input::bound` when your app needs to own, inspect, or programmatically drive cursor position and selection:

### TextArea + TextEditor

```rust
struct State {
    editor: TextEditor,
}

fn create_state(&self, _props: &Self::Properties) -> Self::State {
    State {
        editor: TextEditor::new(""),
    }
}

fn view(&self, ctx: &Context<Self>) -> Element {
    TextArea::bound(&ctx.state.editor)
        .on_change(ctx.link().callback(|ev: TextAreaEvent| Msg::EditorChanged(ev)))
}

fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
    match msg {
        Msg::EditorChanged(ev) => {
            ev.apply_to(&mut ctx.state.editor);
            Update::render()
        }
    }
}
```

`Input` hides its selection when it loses keyboard focus. A selection made by pointer
without taking focus stays visible, so users can see what they are copying.

Selections remain visible by default when a `TextArea` loses focus through
keyboard or programmatic focus changes, matching `DocumentView`. Use
`show_selection_when_unfocused(false)` to opt out, and set
`unfocused_selection_style(...)` or `inherit_unfocused_selection_style()` to tune
that inactive highlight. Inherited/default `TextArea` selection styles resolve
against `theme.text_selection`, not the list/item `theme.selection` role.

With wrapping enabled, an editable line that exactly fills the content width places its caret at
column zero of a continuation row. Typing a space turns that caret row into content without moving
the completed full-width word from the preceding row. Cursor-only movement after that edit keeps the
same visual continuation row and word break until the text or wrapping constraints change. Auto
height reserves this caret-adjusted continuation capacity independently of the current cursor.

For large wrapped documents, keep the same editor mounted. At the same
content width and tab spacing, plain multiline text can reuse the row breaks
of unchanged lines, including a tail shifted by inserting or removing a
newline. Changing text releases the previous caret reservation. An edit
inside one long paragraph can still rewrap that entire paragraph. See
[wrapped editor performance](perf.md#wrapped-editor-edits) for the limits.

Plain text wraps between grapheme clusters. For example, 👩‍💻 stays together
and advances two cells even before a tab. Cursor, selection and decoration
offsets still refer to UTF-8 bytes.

For large source files, `TextAreaPreset::Code` disables wrapping. In this mode
the editor can reuse the displayed widths of unchanged lines across edits,
including lines shifted by a newline insertion or deletion. It still scans
the text and updates byte ranges for the whole document. Changing the tab
display width, folding lines, or adding inline hints or placeholders can
require fresh measurements. The horizontal scroll range uses the displayed
line widths, so a joined emoji such as 👩‍💻 occupies two columns.

### Syntax highlighting

Enable `syntax-lipan` to use [lipan-syntax](https://github.com/tui-lipan/lipan-syntax)
in an editor. The feature works independently of `syntax-syntect` and
`syntax-extra`. Attach the strategy to the widget so the same editor state
can drive a plain or highlighted view. Version 0.2 recognizes JSX and TSX,
embedded code in Vue and Svelte, and SQL tagged templates. This strategy
applies lexical colors. Semantic overlays and fold ranges are available
directly through the standalone library.

```rust
use tui_lipan::{LipanSyntax, TextArea};

let editor = TextArea::new("fn main() {}")
    .color_strategy(LipanSyntax::from_path("src/main.rs"));
```

- `LipanSyntax::from_path(path)` checks the filename and extension without
  opening the file. An unknown path falls back to the default strategy.
- `LipanSyntax::default()` uses the widget's `.language(...)` hint, then checks
  the source for clues such as a shebang. Unrecognized text stays plain.
- `LipanSyntax::new("rust")` pins a language by name or alias. An unknown
  explicit name selects plain text.

The editor reuses [unchanged highlighted lines](perf.md#incremental-editor-highlighting)
across edits. Colors come from the app's `Theme::syntax` palette. Supply
`.palette(custom_palette)` on the strategy to keep explicit colors under a
`ThemeProvider`.

For a read-only file or a Markdown preview, see
[DocumentView highlighting](widgets/display.md#syntax-highlighting).
The [TextArea reference](widgets/input.md#syntax-highlighting) also covers
Syntect grammars and named themes.

### Input + TextInput

```rust
struct State {
    input: TextInput,
}

fn create_state(&self, _props: &Self::Properties) -> Self::State {
    State {
        input: TextInput::new(""),
    }
}

fn view(&self, ctx: &Context<Self>) -> Element {
    Input::bound(&ctx.state.input)
        .placeholder("Type here...")
        .on_change(ctx.link().callback(|ev: InputEvent| Msg::InputChanged(ev)))
}

fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
    match msg {
        Msg::InputChanged(ev) => {
            ev.apply_to(&mut ctx.state.input);
            Update::render()
        }
    }
}
```

`Input::bound(&state)` reads the value, cursor, and anchor from the `TextInput` state bundle for fully controlled cursor and selection state. The `InputEvent::apply_to` helper writes all three fields back in one call. If you only need the text value, `Input::new(value)` is sufficient and preserves cursor and selection automatically.

`TextArea` clear shortcuts use the widget's internal editor and emit the normal
change/edit callbacks. Prefer `TextArea::clear_bindings(bindings)` or the
keymap `clear` action over replacing the controlled value externally when you
want undo to restore the pre-clear buffer.

`TextArea::vim_motions(true)` adds TextArea-only Normal/Insert/Visual/VisualLine
modal editing on top of the widget's internal editor state. Vim-enabled TextAreas
start in Normal mode. Visual-mode motions update the cursor and anchor through
normal `TextAreaEvent` state sync; VisualLine mode keeps selections expanded to
whole logical lines while drawing the caret on the active selected line. Mouse
double/triple-click and drag selections enter Visual mode automatically. Vim
undo/redo uses Normal `u` and `ctrl+r`. The Vim layer also handles delete/yank/change
operators, lowercase word motions, uppercase WORD motions (`W` / `B` / `E`) over
non-whitespace runs, `x`/`X`, `o`/`O`, `p`/`P`, registers, search, marks, text
objects, and repeat (`.`) through the same `TextAreaEvent`/`TextEditEvent`
emission path.
Searches render a bottom search bar on the focused TextArea, move the cursor into
that bar while typing, right-align the current match count, underline visible
matches, and give the active target a distinct background highlight as `Enter`,
`n`, and `N` navigate results. After `Enter`, the bottom bar disappears and the
same `[current/total]` count is mirrored after the text on the visible row
containing the current match. Normal `Esc` hides the visible search feedback
without forgetting the stored query.
Observe mode changes with `TextArea::on_vim_mode_change`; store the emitted
`TextAreaVimMode` only when your app wants a status indicator or mode-aware
styling.

### TextEditEvent

Both `Input` and `TextArea` emit `TextEditEvent` through their `on_edit` callback for structured edit tracking:

```rust
pub struct TextEditEvent {
    pub start: usize,                // Byte offset where the edit began
    pub deleted: Arc<str>,           // Text that was removed
    pub inserted: Arc<str>,          // Text that was inserted
    pub cursor_before: usize,        // Cursor position before the edit
    pub anchor_before: Option<usize>,// Anchor position before the edit
    pub cursor_after: usize,         // Cursor position after the edit
    pub anchor_after: Option<usize>, // Anchor position after the edit
    pub kind: TextEditKind,          // Type of edit
}

pub enum TextEditKind {
    Insert,
    DeleteBackspace,
    DeleteForward,
    Replace,
}
```

Clear operations are reported as `TextEditKind::Replace` through the same
`TextAreaEvent` / `TextEditEvent` path as other text edits.

Keyboard undo and redo report the replayed group as one
`TextEditKind::Replace`. For example, undoing a typed word reports the whole
word in `deleted`. The before positions reflect the selection when you
invoked undo, and the after positions reflect the restored selection.
Calls made directly on your own editor model do not invoke widget callbacks.

Wire it up via `on_edit`:

```rust
use tui_lipan::TextEditEvent;

TextArea {
    editor: ctx.state.editor.clone(),
    on_edit: ctx.link().callback(|ev: TextEditEvent| Msg::OnEdit(ev)),
}
```

### Tracking decorations across edits

When accepting an edit, call `TextEditEvent::map_range` once for each stored
highlight. Pass a half-open range of UTF-8 byte offsets from the old text.
The result uses byte offsets in the new text.

```rust
use tui_lipan::{TextAreaDecoration, TextEditEvent};

fn update_styles(styles: &mut Vec<TextAreaDecoration>, edit: &TextEditEvent) {
    styles.retain_mut(|style| {
        let Some(range) = edit.map_range(style.range.clone()) else {
            return false;
        };
        style.range = range;
        true
    });
}
```

Typing at either edge leaves the new text outside the highlight. Typing
or replacing text strictly inside extends the highlight across the change.
If an edit removes one end, only the surviving text stays highlighted. An
empty or fully replaced range maps to `None`. If undo should also restore
a discarded highlight, keep its previous range in your own history or
recompute it from the restored text.

Multi-cursor edits arrive as a single replacement from the first edit
through the last. A highlight entirely between those edits also falls
inside that replacement and will be removed. Recompute syntax-dependent
styles from the resulting text when necessary.

### LineIndex and text coordinates

`LineIndex` converts canonical UTF-8 byte offsets into snapshot line/column
coordinates for editor integrations. Build it from the current text and rebuild
it whenever the text changes:

```rust
use tui_lipan::LineIndex;

let index = LineIndex::new(editor.text());
let pos = index.byte_to_position(editor.text(), editor.cursor());
let byte = index.position_to_byte(editor.text(), pos);
```

Columns are Unicode scalar counts by default. Use
`byte_to_position_with_encoding` / `position_to_byte_with_encoding` with
`TextEncoding::Utf8` or `TextEncoding::Utf16` when talking to protocols that use
byte or UTF-16 columns. Empty text has one logical line, trailing `\n` creates a
final empty line, and only `\n` is treated as a line break.

---

### Local editor updates

When a controlled `TextArea` is the only thing changing, use a unique element key
and give the editor a width independent of its text. Apply the event in the owning
component before requesting a refresh.

```rust,ignore
Msg::Changed(event) => {
    event.apply_to(&mut ctx.state.editor);
    ctx.text_area_edit("prompt", &ctx.state.editor)
}
```

This returns a render request. For simple single-row edits, the runtime can
refresh the focused editor and its caret immediately. The next layout rebuilds
the owning view before using the retained tree. Wrapping, selection, secondary cursors,
visible scrollbars and views that read caret metrics use normal reconciliation.

Return `Update::render()` whenever other output depends on the edit. Examples
include an autocomplete popup, a character count, and a shortcut callback that
captured the old cursor. An unchanged callback can read current state instead.

## Text motion helpers (`text_motion`)

`TextArea`'s vim mode word/WORD/line motions (`w`/`b`/`e`, `W`/`B`/`E`, `0`/`^`/`$`) are pure,
byte-offset functions with no dependency on `TextEditor`/`TextArea` state. They're exposed
publicly through `tui_lipan::text_motion` (and re-exported at the crate root) so host apps that
render their own text grids — for example a terminal emulator's scrollback copy mode — can reuse
the same algorithms instead of reimplementing vim motion from scratch.

| Function | Motion | Description |
|----------|--------|-------------|
| `word_forward_start(text, cursor)` | `w` | Start of the next word |
| `word_backward_start(text, cursor)` | `b` | Start of the previous word |
| `word_end(text, cursor)` | `e` | End of the current/next word |
| `big_word_forward_start(text, cursor)` | `W` | Start of the next WORD (whitespace-delimited, punctuation included) |
| `big_word_backward_start(text, cursor)` | `B` | Start of the previous WORD |
| `big_word_end(text, cursor)` | `E` | End of the current/next WORD |
| `line_start_at(text, cursor)` | `0` | Start of the line containing `cursor` |
| `line_end_at(text, cursor)` | `$` | One past the end of the line (exclusive of the newline) |
| `first_nonblank_in_line(text, line_start, line_end)` | `^` | First non-blank byte in `text[line_start..line_end]`, or `line_end` if the line is blank |

```rust
use tui_lipan::text_motion::{word_forward_start, word_end};

let text = "cat dog";
assert_eq!(word_forward_start(text, 0), 4); // -> start of "dog"
assert_eq!(word_end(text, 0), 3);           // -> one past "cat"
```

**Cursor convention:** offsets are "insertion points", matching `TextEditor`/`TextInput` — a
cursor value `N` sits *between* the bytes at `N - 1` and `N`, not "on" the character at `N`. This
matters most for `word_end`/`big_word_end`, which land one byte **past** the word's last
character (the result can equal `text.len()` and isn't always a valid index to read a character
from). If your own cursor model tracks a selected *cell* instead (as in a terminal grid), convert
to an insertion point — add the byte width of the character under the cursor — before calling
`word_end`/`big_word_end`, then map the result back down to the cell at `offset - 1`. Feeding a
cell's own start byte directly in breaks the case where the cursor already sits on a word's last
character: since that byte still belongs to the current word, the motion re-finds the same word's
end instead of advancing to the next word.

---

## Examples

- `examples/text_area.rs` - Two `TextEditor` instances driving `TextArea` widgets
- `examples/text_area_sentinels.rs` - `TextEditor` with inline sentinels and snapshots
- `examples/todo.rs` - `TextInput` for new item entry
- `examples/inline.rs` - `TextInput` with insert mode
- `examples/opencode_home.rs` - `TextEditor` in a multi-panel layout
- `examples/search_lists.rs` - `TextInput` for filter-as-you-type

## Imports

`TextEditor` and `TextInput` are available from both `tui_lipan::prelude::*` and the crate root:

```rust
use tui_lipan::prelude::*;
// or directly from the crate root:
use tui_lipan::{TextEditor, TextInput};
```

Lower-level edit and line-index types (`TextEditEvent`, `TextEditKind`, `LineIndex`,
`TextPosition`, `TextRange`, `TextEncoding`) are exported from the crate root:

```rust
use tui_lipan::{LineIndex, TextEditEvent, TextEditKind, TextEncoding, TextPosition, TextRange};
```

The `text_motion` module functions (`word_forward_start`, `word_backward_start`, `word_end`,
`big_word_forward_start`, `big_word_backward_start`, `big_word_end`, `line_start_at`,
`line_end_at`, `first_nonblank_in_line`) are available from both `tui_lipan::text_motion` and the
crate root:

```rust
use tui_lipan::text_motion::{word_forward_start, word_end};
// or directly from the crate root:
use tui_lipan::{word_forward_start, word_end};
```

## Logical lines and positions

Use `TextEditor::go_to_position(TextPosition { line, column })` for a command
that moves a bound editor once. It clears the selection. `select_to_position`
extends it. Both clamp zero-based logical lines and Unicode scalar columns
using [LineIndex](#lineindex-and-text-coordinates). A tab, a wide character or
a sentinel each counts as one scalar. A virtual hint contributes zero.
The builder `TextArea::go_to_position` sets a controlled cursor in its current
value. Applying it on every render keeps the cursor there. An explicit scroll
target takes precedence over automatic cursor reveal.

For example, the [code editor](examples.md) converts a one-based
line and column to a position before jumping. Its model also supports these
commands, each recorded as one undo step when the text changes.

| Method | Effect |
| --- | --- |
| `indent_lines("  ")` | Add a prefix of spaces or tabs to each touched line |
| `outdent_lines(4)` | Remove one leading tab or up to four leading spaces per line |
| `insert_indented_newline()` | Replace the selection with a newline and the indentation before the insertion point |
| `toggle_line_comment("//")` | Add the marker and a space after indentation, or strip the marker and one optional space if every nonblank line has it |

Line commands work on the current line or the logical lines touched by a
selection, irrespective of soft wraps. A selection ending exactly at the start
of a later line excludes that line. Both endpoints follow the original content,
including for a backward selection. Indentation and comment commands emit a
single range replacement through the widget's `on_edit` callback.

## Folding and multiple cursors

Run `cargo run --example code_editor`. F2 toggles the sample function body.
F3 adds a cursor on the next line. Type at several positions, undo with Ctrl+Z
and press Esc to keep only the primary cursor. The example owns these shortcuts.

```rust
use tui_lipan::{TextArea, TextEditor};

let mut editor = TextEditor::new("one\ntwo\nthree\nfour");
editor.set_secondary_cursors([14]); // start of "four"
let area = TextArea::bound(&editor).folded_lines(std::iter::once(0..3));
editor.insert_str("> ");
assert_eq!(editor.text(), "> one\ntwo\nthree\n> four");
assert_eq!(editor.secondary_cursors(), &[18]);
assert!(editor.undo());
assert_eq!(editor.secondary_cursors(), &[14]);
```

Pass zero-based, half-open logical line ranges to `TextArea::folded_lines`.
The first line remains visible and shows a clipped count such as `… +2`.
Overlapping ranges merge. Empty and single-line ranges have no effect.
The app supplies the ranges for each revision. Omit a range to expand it.
A cursor inside a body temporarily reveals that block. Up and Down follow
visible rows. Line numbers, byte offsets and selections refer to the full
source, so editing a selection across a fold also changes hidden text.

`TextEditor::indentation_folds(tab_width)` discovers nested blocks in source
order. A deeper indentation starts a block on the previous nonblank line.
Blank lines inside the body are included. Trailing blanks and closing
delimiters aligned with the header stay outside the fold. Use the same
tab width as `TextArea::tab_display_width`.

The [code editor example](../examples/code_editor.rs) lists foldable headers
using `TextAreaGutter::signs` and passes only collapsed blocks to `folded_lines`.
`TextArea::on_gutter_click` receives the zero-based source line. The example
toggles that header on a click and the innermost enclosing block on F2.

Use `TextEditor::set_secondary_cursors` to replace the extra byte offsets.
They clamp to UTF-8 boundaries and exclude duplicates and the primary cursor.
Adding them clears the primary selection. Focused editable areas show extra
cursors as reversed cells. A secondary cursor at the end of a full wrapped
line gets a continuation row. Inspect `secondary_cursors()` after applying a
`TextAreaEvent` with `apply_to` to receive the updated positions.

Typing, inserting a string, default text paste, Backspace and Delete operate
at each insertion point. Each operation creates one undo step. Undo and redo
restore all participating cursors. Coincident points merge after deletion.
`on_edit` reports a single range replacement spanning the affected text.
Newline indentation and tab expansion use the primary cursor's settings and
column. Word deletion and line editing commands target the primary cursor.
When they change text, they dismiss extra cursors. Undo restores those
cursors and their selections.

Use `set_secondary_selections` with `(anchor, cursor)` byte pairs to add
ranges in either direction. Overlaps merge. Read `secondary_selections()`
for sorted half-open `(start, end)` pairs in the same order as
`secondary_cursors()`. A plain caret has equal endpoints. A replacement
edits all ranges in one undo step. Undo restores the original selections.

`select_next_occurrence()` starts by selecting the word at the primary
cursor. With a selection, each call adds the next literal match as the
new primary selection, wrapping once. It returns false when no more
matches are available. Try F4 in `cargo run --example code_editor`.

**Migration from 0.62**. Arrows, word movement, Home and End now move all
active cursors. Shift extends each selection. To return to a single cursor
before moving, call `clear_secondary_cursors()` explicitly. The example
binds Esc to clear both the extra cursors and the primary selection.
Direct cursor placement and Select All still return to one cursor.

## TextArea Tab Behavior

`TextArea::tab_stop(bool)` controls sequential focus traversal. Literal tab rendering uses the
separate `tab_display_width(u8)` setter (default `8`); this replaces the old numeric
`tab_stop(u8)` API. Use `tab_width(u8)` to insert spaces through the next column multiple, or
`insert_tab(true)` to insert a literal tab instead of moving focus.

With `indent_selection(true)` and either insertion setting enabled, Tab
indents the selection by one unit and Shift+Tab outdents the selection or
current line. With no indentation to remove, Shift+Tab can move focus.
For literal tabs, outdent uses the display width for space-prefixed lines.
`auto_indent(true)` follows the active newline binding. Set
`line_comment("//")` or `line_comment("#")` for Ctrl+/ on hosts that report
that key. Paste keeps its own indentation. See [presets](enums.md#textareapreset).

## TextArea metrics, decorations, and state callbacks

For editor integrations, keep byte offsets as the source of truth and use
`LineIndex`/`TextPosition` only as projections. A keyed `TextArea` can be read on
the next frame with `Context::text_area_metrics(key)`, which includes viewport,
gutter, scrollbar, logical/visual line ranges, and cursor rectangles without
backend-specific types.

External highlights can be supplied as byte-range `TextAreaDecoration`s.
`Range`, `WholeLine`, and `Underline` styles render before selection so the
selected text style remains highest priority. `Underline` enables the underline
modifier automatically. Add virtual content with `TextArea::virtual_text`
or `TextArea::virtual_texts`.

`TextAreaVirtualText::inline(anchor, spans)` renders styled inlay text before the
anchor byte. It occupies terminal columns, affects wrapping/cursor rectangles and
mouse hit-testing, but never enters `value`, edits, undo/redo, or selection byte
ranges. A cursor at the anchor is drawn after the virtual text. With inline
hints enabled, wrapping, vertical movement and mouse clicks still count
joined emoji such as 👩‍💻 as two cells, including on lines without hints.
Use `TextAreaVirtualText::eol(anchor, spans)` for end-of-line diagnostics. EOL text
is clipped at the viewport edge and does not reflow the line.

Use `on_editor_state_change` when one coherent cursor/selection/edit callback is
preferable to multiple widget-specific callbacks. Existing `on_change`,
`on_edit`, `on_scroll`, and `on_vim_mode_change` behavior is unchanged.

## Context menus

`Input::on_context_menu` and `TextArea::on_context_menu` take `Callback<MouseEvent>`.
They report a right-button press inside the content viewport without moving the
caret, changing selection, or applying clipboard fallback. The application owns
the menu and its actions. The handler consumes subsequent drag/release events.
See [context-menu requests](events.md#context-menu-requests) for item-aware menus
on documents and diffs.
