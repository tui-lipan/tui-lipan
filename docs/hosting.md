# Hosting

A host shows a tui-lipan app somewhere other than a terminal. `tui_lipan::host` holds the types
it works with.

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

- Colors are symbolic (`Reset`, named, indexed, RGB). Resolve them against the host's palette, so
  a palette change is a repaint.
- `modifiers().underline` is the underline's shape and `underline_color()` its color. A terminal
  pane's shapes and colors arrive as its program asked for them.
- `hyperlink()` names the OSC 8 link of a pane's cell. Equal means the same link. Its destination
  was written by the program: show it, but let the app open it.
- Damage is relative to the last frame reported as presented. Drawing it over that frame gives the
  new one, and it never splits a wide glyph.

## Presenting

A host answers each frame by its `generation`:

| `PresentOutcome` | Meaning |
|------------------|---------|
| `Presented` | The frame shows. Terminal presentation tokens in it are released |
| `NotPresented` | What was shown before still is. The changes stay part of the next frame |
| `Lost` | Nothing the host had can be relied on. The next frame is damaged in full |

A frame the host was given but never answered for counts as `NotPresented` once the next is asked
for, and an answer for an older generation is ignored.
