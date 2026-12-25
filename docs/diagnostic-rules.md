# Diagnostic rules

These rules look for layout, focus and identity problems in one
[semantic snapshot](automation.md#snapshot-formats). They report geometry and
state. Use them to investigate the cause. A finding at one viewport can be fine at another, so check
the sizes you support.

Errors come first, then warnings, in a stable order.

| Code | Severity | Reported when |
| --- | --- | --- |
| `duplicate_automation_id` | error | Several widgets have the same ID. |
| `focus_hidden` | error | The focused widget has no visible cells. |
| `hidden_control` | error or warning | Enabled controls have no visible cells. It is a warning if their container is hidden too, because an app can collapse a pane on purpose. |
| `overlapping_controls` | error or warning | Two enabled controls on one layer share cells. It is an error if one covers the other entirely. |
| `unsupported_snapshot` | error | The snapshot has another schema, so nothing was checked. |
| `clipped_control` | warning | A control shows only in part, cut by a container or the screen. |
| `hidden_text` | warning | Text has no visible cells. |
| `missing_automation_id` | warning | A control has no ID and shares its role and name, so `@role=Name` is ambiguous too. |
| `modal_without_focus` | warning | An open modal has focusable controls but none has focus. |
| `name_does_not_fit` | warning | A button, checkbox or radio option is narrower than its name. |

## Read a finding

Every finding has `code`, `severity`, `id`, `role`, `message`, `bounds` and
`clipped_bounds`. Some rules add more fields.

- `name` finds a control without an ID. It is cut after 40 characters.
- `count` is the number of widgets behind the finding. The other fields describe
  the first one.
- `container` is the nearest visible container of hidden widgets, or the one that
  cuts a clipped control. It is `null` when the screen does.
- `related` is the other control of an overlap.
- `name_width` is the least number of cells the name needs.

When space runs out, layout usually shrinks a widget instead of clipping it.
Then `bounds` and `clipped_bounds` agree, and only `hidden_control` or
`name_does_not_fit` shows the problem.

## Fix common findings

- **Hidden or clipped controls** — put the content in a `ScrollView`, give the
  container more room or use another layout at that size.
- **`name_does_not_fit`** — narrow the siblings, or stack the controls at that
  width. A crowded row shrinks a control below its `min_width` too. The snapshot
  has one name, which can be the label or a `semantic_name`. Ignore the finding
  on an icon button with a longer accessible name.
- **`modal_without_focus`** — with `Modal::auto_focus(false)`, Tab does nothing
  until the app requests focus inside the modal.
- **`missing_automation_id`** — add `.automation_id("…")` to the control or to a
  wrapper that holds only that control.

## What is left out

- Content that a scrollable or custom viewport cuts off. A `ScrollView` can also
  leave rows outside its viewport out of the snapshot.
- Disabled controls, and everything behind an open modal except duplicate IDs.
- Parts of a composite control, such as list rows, tabs, table cells and the days
  of a date picker that has a value.
- Overlaps between overlay layers, and with a container that has a name or
  actions, such as a floating window.
- Buttons as narrow as a sibling whose name does not fit either. These are
  usually icons, but a row squeezed evenly looks the same.
- Clickable areas without a control role, and controls that only the mouse can
  reach. The snapshot does not list an app's key bindings.
- Truncated text. Colors and contrast are not part of the snapshot.

When the app refuses to produce a snapshot because of duplicate IDs, the CLI
reports `duplicate_automation_id` for the whole application with null bounds and the conflicting ID when available.

Findings never include values, descriptions or the content of text widgets. They
omit the name of a sensitive or masked control. Other names are included, as in
the snapshot itself, so a button named after user data shows that name.
