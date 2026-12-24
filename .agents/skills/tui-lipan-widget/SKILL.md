---
name: tui-lipan-widget
description: >-
  Add or change tui-lipan framework widgets. Use when choosing a composite or
  primitive, implementing builders, measurement, reconciliation or rendering,
  or wiring widget themes, automation, keyboard and mouse behavior.
---

# Implement a tui-lipan widget

In the framework checkout, use `docs/widget-authoring.md` for the end-to-end
checklist. Start with the smallest existing widget that exercises the same behavior.

## Choose a representation

- For reusable composition, return an `Element` from a helper or implement
  `From<Composite> for Element` on a builder. Give a composite with its own
  state a child component. Pure composites need no node variant or renderer.
- For a primitive, check the guide's acceptance criteria. Identify what needs
  custom measurement, node state, drawing, input or scrollbar regions.
- For both, describe the user-facing role, name, state, actions and sensitive
  values in the semantic tree. See `src/automation/semantic.rs` and
  `docs/automation.md`. Preserve app-authored automation IDs.
- When a composite filters or reorders rows of an internal `List`, call
  `ListItem::identified_by` with what identifies the source item. When siblings pass one
  focus key among them, call `Element::semantic_item` on each. Never use label text.

## Trace a primitive through the code

Use the compiled Button implementation as the template. Follow the same variant
through these files when adding a widget or tracing a lost property.

| Stage | Example | What to check |
| --- | --- | --- |
| Builder | `src/widgets/button/mod.rs` | Defaults, setters, conversion to `Element`, geometry inputs to `LayoutHash` |
| Runtime | `src/widgets/button/node.rs` | Builder-to-node conversion, `WidgetNode` behavior and runtime state |
| Measurement | `src/widgets/button/layout.rs` | Cell width, empty content, padding and saturation |
| Reconciliation | `src/widgets/button/reconcile.rs` | Pass `LayoutConstraints` via `SimpleLeafReconcile` for simple leaves |
| Paint | `src/render/renderers/button.rs` | Clip bounds, state styles and focus chrome |

Preserve runtime state on node reuse. For expensive derived output, key caches by
all inputs that affect the result. Use `tui-lipan-layout-debug` for stale sizes.

## Wire a new primitive

1. Pick a category in `src/widget_manifest.rs` for constraints, dimensions and hashing.
   It drives tags, standard dimensions and layout hash dispatch. Only wrappers with
   special axis behavior need `src/layout/axis.rs` changes.
2. Follow the guide's mandatory wiring table for manual enums, module visibility,
   measurement, reconciliation, children, render dispatch and public exports.
   Regenerate delegation with `python3 scripts/generate-node-kind-delegate-arms.py --write`.
3. For child builders check `src/core/ui_children.rs`. For named `rsx!` constructor
   keys update `CONSTRUCTOR_KEYS` in `crates/tui-lipan-macro/src/rsx_expand.rs`.
4. Prefer `Flex(1)` on the main axis for containers and fill widgets, `Auto` for
   content-sized widgets. Check exact defaults per axis. When defaults change,
   regenerate with `python3 scripts/generate-widget-defaults.py --write`.
   After any builder change also run `python3 scripts/generate-widget-api.py --write`,
   which supplies `lipan describe`.
5. Resolve roles where effective styles are computed. `ThemeProvider` scopes the
   theme. Keep explicit user styles and support replace, extend and inherit on
   state overlays through `StyleSlot`. See `docs/styling.md`.
6. For interactive widgets read [event handling](references/event-handling-patterns.md).
   Follow the guide's construction rules for framework-produced event payloads.

## Verify the change

Exercise the relevant behavior through the closest existing test or example.
For a new widget, include a runnable example and declare any `required-features`
in `Cargo.toml`. Check the rendered result with `tui-lipan-visual`.
Follow the framework's API, test and verification instructions. The Format job
checks variant parity, delegation, style slots, focus, defaults and exports.
