---
name: tui-lipan-app-builder
description: >-
  Build or refactor apps, screens and examples with tui-lipan in any repository.
  Use when a task involves components, props, messages, callbacks, reusable views,
  focus routing, async commands, or app-author documentation.
---

# Build a tui-lipan app

## Start with the target version

Check the workspace's `Cargo.toml`, resolved version, enabled features and nearest
screen. Reuse its theme, wrappers, imports and validation workflow. Prefer the
workspace's source and matching docs when they differ from this skill.

- In the framework checkout, use `tui-lipan-rag` and the relevant guide.
  `docs/quick-start.md` covers imports and features, `docs/components.md` covers
  lifecycle and update scope, and `docs/macros.md` shows constructor and child syntax.
- In an app checkout, inspect the pinned dependency or corresponding upstream docs.
  Cargo aliases and optional features from the framework repo may be absent.
- For a runnable pattern see the [examples map](references/examples-map.md).
  For widget and callback choices see [widget selection](references/widget-selection.md).

## Compose the screen

1. If composition is unsettled, use `tui-lipan-visual` to sketch it first. Keep
   the stable view helper when promoting the sketch to a component.
2. Prefer `ui!` in `view()` and builders for parameterized helpers. Match existing
   `rsx!` when editing it. Return `Element::empty()` for an empty branch.
3. Put shared panel chrome, button variants and sizing in helpers returning
   `Element`. Pass labels, children, keys and callbacks at the call site. Use
   a composite builder for configurable reuse or a child component for local
   state, lifecycle and scoped messages.
4. Use `App::theme` for app defaults and `ThemeProvider` for scoped overrides.
   Set shared backgrounds on the parent that paints them. Set foreground colors
   where needed. Use `Frame` for chrome or clipping and stacks for plain layout.
5. Check defaults per axis before setting lengths. Account for gaps, padding
   and flexible siblings when reserving space for fixed toolbars or sidebars.

## Connect state and work

- Mount a component instance. Use `Properties = ()` or typed `Clone + PartialEq`
  props for immutable inputs and callbacks. Keep mutable UI data in `State`.
  Let the owner handle changes in `update()` through typed messages.
- Send child events through callback props. Only mirror controlled state when
  the parent needs it. Use state for dialogs and `ctx.toast()` for brief feedback.
- Launch startup work in `init()`. Move blocking work to `ctx.link().command(...)`.
  For live queries use `command_keyed(..., TaskPolicy::LatestOnly, ...)`.
- Return `Update::none()` for no change or `Update::command_only(cmd)` for work
  with no immediate redraw. Use `Update::render()` or `render_with_command(cmd)`
  for a changed subtree. Reserve `Update::full()` for root-wide changes.

## Route input

- Give dynamic children and focus targets stable `.key(...)` values. Use separate
  `.automation_id(...)` values for scripted interactions.
- Restore focus after mode or dialog changes with `ctx.request_focus(...)`.
  Drive active panel chrome with `ctx.has_focus_within_key(...)`.
- Return `KeyUpdate::handled(...)` to stop bubbling and `unhandled(...)` to
  continue. A focused Button tries its key handler before Enter or Space
  activates `on_click`. Editable widgets get first chance at paste, then
  `Component::on_paste` bubbles through ancestors.
- For shortcuts and chords consult `docs/keybindings.md`. For focus traversal
  and bubbling see `docs/focus.md`.

## Verify the result

Exercise keyboard flows, message delivery and async transitions with behavior
tests. For focus traversal use `TestBackend::focus_next()`, `focus_prev()` and
`focused_key()`. For visible changes use `tui-lipan-visual` to inspect PNGs
and snapshots at narrow, realistic and roomy sizes. Document changed controls,
keybindings and setup. If a framework limitation blocks a clean implementation,
identify it explicitly.
