use std::sync::Arc;
use std::time::Duration;

use super::HostedApp;
use crate::OverlayId;
use crate::automation::ClockMode;
use crate::capture::{CellModifiers, CursorShape};
use crate::core::component::Component;
use crate::core::event::MouseButton;
use crate::host::{
    BackdropChannels, BackdropTransform, Damage, HostEvent, HostPointer, HostPointerKind,
    HostProfile, HostScroll, Hyperlink, PixelSize, PresentOutcome, PresentationFrame, ScrollDelta,
    SurfaceId, Wait,
};
use crate::prelude::*;
use crate::{CellEffect, EffectCell, EffectContext};

const CELL: PixelSize = PixelSize {
    width: 10,
    height: 20,
};

#[derive(Clone, Debug, PartialEq, Eq)]
struct FlatCell {
    symbol: String,
    width: u16,
    fg: Color,
    bg: Color,
    underline_color: Color,
    modifiers: CellModifiers,
    hyperlink: Option<Hyperlink>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct FlatCursor {
    column: u16,
    row: u16,
    shape: Option<CursorShape>,
    color: Option<Color>,
    blinking: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct FlatFrame {
    width: u16,
    height: u16,
    cells: Vec<FlatCell>,
    cursor: Option<FlatCursor>,
}

fn flatten_frame(frame: &PresentationFrame<'_>) -> FlatFrame {
    assert!(!frame.surfaces.is_empty(), "a frame always has surface 0");
    let base = &frame.surfaces[0];
    let width = base.cells.width();
    let height = base.cells.height();
    let mut cells = Vec::with_capacity(usize::from(width) * usize::from(height));
    for row in base.cells.rows() {
        for cell in row {
            assert!(
                !cell.is_transparent(),
                "surface 0 cells are never transparent"
            );
            cells.push(FlatCell {
                symbol: cell.symbol().to_owned(),
                width: cell.width(),
                fg: cell.fg(),
                bg: cell.bg(),
                underline_color: cell.underline_color(),
                modifiers: cell.modifiers(),
                hyperlink: cell.hyperlink().cloned(),
            });
        }
    }

    let cw = i32::try_from(frame.cell_size.width.max(1)).unwrap_or(1);
    let ch = i32::try_from(frame.cell_size.height.max(1)).unwrap_or(1);
    for surface in &frame.surfaces[1..] {
        if let Some(backdrop) = surface.backdrop {
            let transform = match backdrop {
                BackdropTransform::Dim(amount) => ColorTransform::dim(amount),
                BackdropTransform::Tint { color, amount } => ColorTransform::tint(color, amount),
            };
            for cell in &mut cells {
                let bg = if cell.bg == Color::Reset {
                    frame.background.unwrap_or(Color::Reset)
                } else {
                    cell.bg
                };
                if bg != Color::Reset {
                    cell.bg = transform.apply(bg);
                }
                if surface.backdrop_channels == BackdropChannels::All && cell.fg != Color::Reset {
                    cell.fg = transform.apply(cell.fg);
                }
            }
        }
        let ox = surface.origin.x / cw;
        let oy = surface.origin.y / ch;
        let clip_l = surface.clip.x / cw;
        let clip_t = surface.clip.y / ch;
        let clip_r = (surface.clip.x + i32::try_from(surface.clip.width).unwrap_or(0)) / cw;
        let clip_b = (surface.clip.y + i32::try_from(surface.clip.height).unwrap_or(0)) / ch;
        for (ly, row) in surface.cells.rows().enumerate() {
            let sy = oy + i32::try_from(ly).unwrap_or(0);
            if sy < clip_t || sy >= clip_b || sy < 0 || sy >= i32::from(height) {
                continue;
            }
            for (lx, cell) in row.enumerate() {
                if cell.is_transparent() {
                    continue;
                }
                let sx = ox + i32::try_from(lx).unwrap_or(0);
                if sx < clip_l || sx >= clip_r || sx < 0 || sx >= i32::from(width) {
                    continue;
                }
                let idx = usize::try_from(sy).unwrap() * usize::from(width)
                    + usize::try_from(sx).unwrap();
                let below = cells[idx].bg;
                let bg = match surface.glass {
                    Some(glass) if glass.cells == cell.bg() => {
                        if glass.alpha == 0.0 {
                            below
                        } else {
                            Paint::from_color_alpha(glass.color, glass.alpha).flatten_over(below)
                        }
                    }
                    _ => cell.bg(),
                };
                cells[idx] = FlatCell {
                    symbol: cell.symbol().to_owned(),
                    width: cell.width(),
                    fg: cell.fg(),
                    bg,
                    underline_color: cell.underline_color(),
                    modifiers: cell.modifiers(),
                    hyperlink: cell.hyperlink().cloned(),
                };
            }
        }
    }

    let cursor = frame.cursor.map(|cursor| {
        let surface = frame
            .surfaces
            .iter()
            .find(|s| s.id == cursor.surface)
            .expect("cursor names an active surface");
        let ox = surface.origin.x / cw;
        let oy = surface.origin.y / ch;
        FlatCursor {
            column: u16::try_from(ox + i32::from(cursor.column)).unwrap(),
            row: u16::try_from(oy + i32::from(cursor.row)).unwrap(),
            shape: cursor.shape,
            color: cursor.color,
            blinking: cursor.blinking,
        }
    });

    FlatFrame {
        width,
        height,
        cells,
        cursor,
    }
}

fn make_host<C: Component<Properties = ()>>(
    component: C,
    cols: u16,
    rows: u16,
    max_surfaces: usize,
) -> HostedApp<C> {
    make_host_with(App::new(), component, cols, rows, max_surfaces)
}

fn make_host_with<C: Component<Properties = ()>>(
    app: App,
    component: C,
    cols: u16,
    rows: u16,
    max_surfaces: usize,
) -> HostedApp<C> {
    let mut profile = HostProfile::new(cols, rows, CELL);
    profile.clock = ClockMode::Controlled;
    profile.max_surfaces = max_surfaces;
    HostedApp::new(
        app.focus_policy(crate::FocusPolicy::Auto),
        component,
        (),
        profile,
        (),
    )
    .expect("host app")
}

fn present_next<C: Component>(app: &mut HostedApp<C>) -> Option<FlatFrame> {
    let frame = app.frame().expect("frame")?;
    let generation = frame.generation;
    let flat = flatten_frame(&frame);
    drop(frame);
    app.presented(generation, PresentOutcome::Presented);
    Some(flat)
}

fn drive_to_rest<C: Component>(app: &mut HostedApp<C>) -> FlatFrame {
    let mut last = None;
    for _ in 0..16 {
        match app.advance().expect("advance") {
            Wait::Now => {
                if let Some(flat) = present_next(app) {
                    last = Some(flat);
                }
            }
            Wait::Until(_) | Wait::Idle | Wait::Exit => break,
        }
    }
    last.expect("produced at least one frame")
}

fn key_event(code: KeyCode) -> HostEvent {
    HostEvent::Key(KeyEvent::new(code, KeyMods::NONE))
}

// --- Command palette test component ---

struct PaletteApp;

#[derive(Default)]
struct PaletteState {
    open: bool,
}

enum PaletteMsg {
    Toggle,
    Close,
}

impl Component for PaletteApp {
    type Message = PaletteMsg;
    type Properties = ();
    type State = PaletteState;

    fn create_state(&self, _: &()) -> PaletteState {
        PaletteState::default()
    }

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        let registry = ctx.command_registry();
        for (id, label) in [
            ("file.open", "Open file"),
            ("file.save", "Save file"),
            ("view.wrap", "Toggle word wrap"),
            ("app.quit", "Quit application"),
        ] {
            registry.register(
                CommandEntry::builder(id)
                    .label(label)
                    .category("Commands")
                    .enabled(true)
                    .handler(Callback::new(|_| {}))
                    .build(),
            );
        }
        Update::none()
    }

    fn update(&mut self, msg: PaletteMsg, ctx: &mut Context<Self>) -> Update {
        match msg {
            PaletteMsg::Toggle => ctx.state.open = !ctx.state.open,
            PaletteMsg::Close => ctx.state.open = false,
        }
        Update::render()
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        if key.code == KeyCode::Char('p') && key.mods == KeyMods::NONE {
            ctx.link().send(PaletteMsg::Toggle);
            return KeyUpdate::handled(Update::render());
        }
        KeyUpdate::unhandled(Update::none())
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let mut root = VStack::new()
            .style(Style::new().bg(Color::Rgb(16, 22, 32)).fg(Color::White))
            .padding(1)
            .gap(1)
            .child(Text::new("Base workspace header"))
            .child(Frame::new().title("Editor").border(true).child(Text::new(
                "Line 1 of background editor\nLine 2 of background editor",
            )));
        if ctx.state.open {
            root = root.child(
                CommandPalette::new()
                    .title("Commands")
                    .width(Length::Px(50))
                    .height(Length::Px(12))
                    .on_close(ctx.link().callback(|_| PaletteMsg::Close)),
            );
        }
        root.into()
    }
}

#[test]
fn command_palette_splits_updates_and_never_reuses_surface_ids() {
    let mut single = make_host(PaletteApp, 80, 24, 1);
    let mut multi = make_host(PaletteApp, 80, 24, 16);

    assert_eq!(drive_to_rest(&mut single), drive_to_rest(&mut multi));

    // Open palette: surface 0 has zero damaged rows, surface 1 holds the opaque modal.
    single.dispatch(key_event(KeyCode::Char('p')));
    multi.dispatch(key_event(KeyCode::Char('p')));
    let single_open = drive_to_rest(&mut single);
    assert_eq!(multi.advance().unwrap(), Wait::Now);
    let (first_id, multi_open) = {
        let frame = multi.frame().unwrap().expect("open frame");
        assert_eq!(frame.surfaces.len(), 2, "command palette should split");
        assert_eq!(
            frame.surfaces[0].damage,
            Damage::Rows(&[]),
            "opening palette must not damage base surface"
        );
        let palette = &frame.surfaces[1];
        assert_ne!(palette.id, SurfaceId::FRAME);
        assert_eq!(palette.damage, Damage::Full);
        assert!(
            palette.cells.rows().flatten().all(|c| !c.is_transparent()),
            "opaque modal cells (including Color::Reset) are not transparent"
        );
        let cursor = frame.cursor.expect("palette search input places cursor");
        assert_eq!(cursor.surface, palette.id);
        let id = palette.id;
        let flat = flatten_frame(&frame);
        let generation = frame.generation;
        drop(frame);
        multi.presented(generation, PresentOutcome::Presented);
        (id, flat)
    };
    assert_eq!(multi_open, single_open);

    // Typing inside the palette damages only surface 1, never surface 0.
    single.dispatch(key_event(KeyCode::Char('s')));
    multi.dispatch(key_event(KeyCode::Char('s')));
    let single_typed = drive_to_rest(&mut single);
    assert_eq!(multi.advance().unwrap(), Wait::Now);
    let multi_typed = {
        let frame = multi.frame().unwrap().expect("typed frame");
        assert_eq!(frame.surfaces.len(), 2);
        assert_eq!(frame.surfaces[1].id, first_id);
        assert_eq!(
            frame.surfaces[0].damage,
            Damage::Rows(&[]),
            "typing in palette must not damage base surface"
        );
        assert!(
            matches!(frame.surfaces[1].damage, Damage::Rows(rows) if !rows.is_empty()),
            "expected partial row damage on palette surface, got {:?}",
            frame.surfaces[1].damage
        );
        let flat = flatten_frame(&frame);
        let generation = frame.generation;
        drop(frame);
        multi.presented(generation, PresentOutcome::Presented);
        flat
    };
    assert_eq!(multi_typed, single_typed);

    // Closing the palette removes surface 1 with zero damage to surface 0.
    single.dispatch(key_event(KeyCode::Esc));
    multi.dispatch(key_event(KeyCode::Esc));
    let single_closed = drive_to_rest(&mut single);
    assert_eq!(multi.advance().unwrap(), Wait::Now);
    let multi_closed = {
        let frame = multi.frame().unwrap().expect("closed frame");
        assert_eq!(frame.surfaces.len(), 1);
        assert_eq!(
            frame.surfaces[0].damage,
            Damage::Rows(&[]),
            "closing palette must not damage base surface"
        );
        let flat = flatten_frame(&frame);
        let generation = frame.generation;
        drop(frame);
        multi.presented(generation, PresentOutcome::Presented);
        flat
    };
    assert_eq!(multi_closed, single_closed);

    // Re-opening allocates a fresh SurfaceId (never reused).
    multi.dispatch(key_event(KeyCode::Char('p')));
    assert_eq!(multi.advance().unwrap(), Wait::Now);
    let frame = multi.frame().unwrap().expect("reopen frame");
    assert_eq!(frame.surfaces.len(), 2);
    assert_ne!(
        frame.surfaces[1].id, first_id,
        "surface ids must never be reused within a host lifetime"
    );
    let generation = frame.generation;
    drop(frame);
    multi.presented(generation, PresentOutcome::Presented);
}

// --- Sliding / restacking solid-bg toasts ---

struct ToastApp;

#[derive(Default)]
struct ToastState {
    first: Option<OverlayId>,
    second: Option<OverlayId>,
}

enum ToastMsg {
    PushTwoSolid,
    DismissFirst,
    PushDefault,
}

impl Component for ToastApp {
    type Message = ToastMsg;
    type Properties = ();
    type State = ToastState;

    fn create_state(&self, _: &()) -> ToastState {
        ToastState::default()
    }

    fn update(&mut self, msg: ToastMsg, ctx: &mut Context<Self>) -> Update {
        let restack = TransitionConfig {
            duration: Duration::from_millis(200),
            easing: Easing::Linear,
        };
        let instant_cfg = TransitionConfig {
            duration: Duration::ZERO,
            easing: Easing::Linear,
        };
        let instant = VisibilityAnimation::new()
            .enter(instant_cfg)
            .exit(instant_cfg);
        match msg {
            ToastMsg::PushTwoSolid => {
                let first = ctx.toast().push(
                    Toast::new("First notification")
                        .frame_style(Style::new().bg(Color::Rgb(30, 40, 60)).fg(Color::White))
                        .duration(30.0)
                        .animation(instant.clone())
                        .restack(restack),
                );
                let second = ctx.toast().push(
                    Toast::new("Second notification")
                        .frame_style(Style::new().bg(Color::Rgb(40, 50, 70)).fg(Color::White))
                        .duration(30.0)
                        .animation(instant)
                        .restack(restack),
                );
                ctx.state.first = Some(first);
                ctx.state.second = Some(second);
            }
            ToastMsg::DismissFirst => {
                if let Some(id) = ctx.state.second.take() {
                    ctx.toast().dismiss(id);
                }
            }
            ToastMsg::PushDefault => {
                ctx.toast().push(
                    Toast::new("Plain default toast")
                        .duration(30.0)
                        .animation(instant),
                );
            }
        }
        Update::render()
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        let msg = match key.code {
            KeyCode::Char('1') => ToastMsg::PushTwoSolid,
            KeyCode::Char('2') => ToastMsg::DismissFirst,
            KeyCode::Char('3') => ToastMsg::PushDefault,
            _ => return KeyUpdate::unhandled(Update::none()),
        };
        KeyUpdate::handled(self.update(msg, ctx))
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        VStack::new()
            .style(Style::new().bg(Color::Rgb(12, 16, 24)).fg(Color::White))
            .child(Text::new(
                "Toast host backdrop line 1\nToast host backdrop line 2",
            ))
            .into()
    }
}

#[test]
fn restacking_solid_toasts_move_origin_without_damaging_cells() {
    let mut single = make_host(ToastApp, 80, 24, 1);
    let mut multi = make_host(ToastApp, 80, 24, 16);

    assert_eq!(drive_to_rest(&mut single), drive_to_rest(&mut multi));

    single.dispatch(key_event(KeyCode::Char('1')));
    multi.dispatch(key_event(KeyCode::Char('1')));
    let single_two = drive_to_rest(&mut single);
    assert_eq!(multi.advance().unwrap(), Wait::Now);
    let (first_id, initial_origin, multi_two) = {
        let frame = multi.frame().unwrap().expect("two toasts");
        assert_eq!(frame.surfaces.len(), 3, "two solid toasts should split");
        assert_eq!(frame.surfaces[0].damage, Damage::Rows(&[]));
        let first = &frame.surfaces[1];
        let result = (first.id, first.origin, flatten_frame(&frame));
        let generation = frame.generation;
        drop(frame);
        multi.presented(generation, PresentOutcome::Presented);
        result
    };
    assert_eq!(multi_two, single_two);

    // Dismiss the bottom (newest) toast; the first (older) toast glides down into its slot.
    single.dispatch(key_event(KeyCode::Char('2')));
    multi.dispatch(key_event(KeyCode::Char('2')));
    let _ = drive_to_rest(&mut single);

    let ch = i32::try_from(CELL.height).unwrap();
    let mut moved_with_zero_cell_damage = false;
    let mut saw_subcell_origin = false;
    let mut last_origin = initial_origin;
    for _ in 0..10 {
        if multi.advance().unwrap() == Wait::Now
            && let Some(frame) = multi.frame().unwrap()
        {
            assert_eq!(frame.surfaces.len(), 2);
            assert_eq!(frame.surfaces[0].damage, Damage::Rows(&[]));
            let first = &frame.surfaces[1];
            assert_eq!(first.id, first_id);
            if first.origin != last_origin {
                assert_eq!(
                    first.damage,
                    Damage::Rows(&[]),
                    "a gliding toast should move its origin without damaging cells"
                );
                if first.origin.y % ch != 0 {
                    saw_subcell_origin = true;
                }
                moved_with_zero_cell_damage = true;
                last_origin = first.origin;
            }
            let generation = frame.generation;
            drop(frame);
            multi.presented(generation, PresentOutcome::Presented);
        }
        single.advance_clock(Duration::from_millis(24));
        multi.advance_clock(Duration::from_millis(24));
        let _ = single.advance().unwrap();
        let _ = present_next(&mut single);
    }
    assert!(
        moved_with_zero_cell_damage,
        "expected gliding toast to move origin with zero cell damage"
    );
    assert!(
        saw_subcell_origin,
        "expected gliding toast to step through sub-cell pixel origins"
    );
    assert!(
        multi.surface_motion_draws_for_test() > 0,
        "expected pure toast restack/fade ticks to use surface-motion fast path without cell repaint"
    );

    // At rest after the glide finishes, flattened surfaces match single surface cell for cell.
    single.advance_clock(Duration::from_millis(500));
    multi.advance_clock(Duration::from_millis(500));
    let single_settled = {
        let _ = single.advance().unwrap();
        present_next(&mut single)
    };
    let multi_settled = {
        let _ = multi.advance().unwrap();
        present_next(&mut multi)
    };
    if let (Some(a), Some(b)) = (single_settled, multi_settled) {
        assert_eq!(b, a);
    }
}

#[test]
fn default_toast_takes_the_background_below_on_its_own_surface() {
    let mut single = make_host(ToastApp, 80, 24, 1);
    let mut multi = make_host(ToastApp, 80, 24, 16);
    assert_eq!(drive_to_rest(&mut single), drive_to_rest(&mut multi));

    single.dispatch(key_event(KeyCode::Char('3')));
    multi.dispatch(key_event(KeyCode::Char('3')));
    let single_flat = drive_to_rest(&mut single);
    assert_eq!(multi.advance().unwrap(), Wait::Now);
    let frame = multi.frame().unwrap().expect("default toast frame");
    assert_eq!(
        frame.surfaces.len(),
        2,
        "a toast without a background still needs its own surface for chrome"
    );
    let glass = frame.surfaces[1].glass.expect("the toast is see-through");
    assert_eq!((glass.cells, glass.alpha), (Color::Reset, 0.0));
    let multi_flat = flatten_frame(&frame);
    let generation = frame.generation;
    drop(frame);
    multi.presented(generation, PresentOutcome::Presented);
    assert_eq!(multi_flat, single_flat);
}

// --- Merge-first & stacking order & surface limit tests ---

#[derive(Debug)]
struct BackdropReaderEffect;

impl CellEffect for BackdropReaderEffect {
    fn apply(&self, _: &mut EffectCell, _: &EffectContext) {}
    fn uses_backdrop(&self) -> bool {
        true
    }
    fn apply_with_backdrop(&self, cell: &mut EffectCell, backdrop: &EffectCell, _: &EffectContext) {
        *cell = backdrop.clone();
    }
}

#[derive(Clone, Copy)]
enum StackScenario {
    DimBackdropModal,
    SpotlightBackdropModal,
    SpotlightOverModal,
    TintBackdropModal,
    FullTintBackdropModal,
    FullDimBackdropModal,
    CustomBackdropEffectModal,
    TranslucentAlphaModal,
    TransparentRootModal,
    UncoloredTextOnTransparentRootModal,
    DimAllModalUnderTwoSolidToasts,
    OpaqueModalUnderDimAllModal,
    OpaqueModalUnderDimBgModal,
    SolidPopover,
}

struct ScenarioApp {
    scenario: StackScenario,
    clicked: bool,
    toasts_pushed: bool,
}

impl ScenarioApp {
    fn new(scenario: StackScenario) -> Self {
        Self {
            scenario,
            clicked: false,
            toasts_pushed: false,
        }
    }
}

impl Component for ScenarioApp {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _: &()) {}

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        if matches!(self.scenario, StackScenario::DimAllModalUnderTwoSolidToasts)
            && !self.toasts_pushed
        {
            self.toasts_pushed = true;
            let instant_cfg = TransitionConfig {
                duration: Duration::ZERO,
                easing: Easing::Linear,
            };
            let instant = VisibilityAnimation::new()
                .enter(instant_cfg)
                .exit(instant_cfg);
            ctx.toast().push(
                Toast::new("Toast A")
                    .frame_style(Style::new().bg(Color::Rgb(30, 60, 90)).fg(Color::White))
                    .duration(30.0)
                    .animation(instant.clone()),
            );
            ctx.toast().push(
                Toast::new("Toast B")
                    .frame_style(Style::new().bg(Color::Rgb(60, 30, 90)).fg(Color::White))
                    .duration(30.0)
                    .animation(instant),
            );
        }
        Update::none()
    }

    fn update(&mut self, _: (), _ctx: &mut Context<Self>) -> Update {
        self.clicked = true;
        Update::render()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let base = VStack::new()
            .style(Style::new().bg(Color::Rgb(18, 24, 34)).fg(Color::White))
            .padding(1)
            .child(
                Text::new(format!("clicked={}", self.clicked))
                    .style(Style::new().bg(Color::Rgb(120, 80, 40)).fg(Color::White))
                    .key("spotlit"),
            )
            .child(Text::new("Underlying content line ".repeat(3)));

        let mut root = ZStack::new().child(base);
        match self.scenario {
            StackScenario::DimBackdropModal => {
                root = root.child(
                    Modal::new()
                        .title("Dimmed")
                        .width(Length::Px(30))
                        .backdrop_style(Style::new().transform_bg(ColorTransform::dim(0.35)))
                        .child(Text::new("Modal over dim backdrop")),
                );
            }
            StackScenario::SpotlightBackdropModal | StackScenario::SpotlightOverModal => {
                if matches!(self.scenario, StackScenario::SpotlightOverModal) {
                    root = root.child(
                        Modal::new()
                            .title("Lower")
                            .width(Length::Px(48))
                            .child(Text::new("This dialog must also dim")),
                    );
                }
                root = root.child(
                    Modal::new()
                        .title("Spotlit")
                        .chrome(crate::style::OverlayChrome::soft())
                        .width(Length::Px(30))
                        .backdrop_style(Style::new().transform_bg(ColorTransform::dim(0.35)))
                        .spotlight([Key::from("spotlit")])
                        .child(Text::new("Modal with spotlight")),
                );
            }
            StackScenario::TintBackdropModal => {
                root = root.child(
                    Modal::new()
                        .title("Tinted")
                        .width(Length::Px(30))
                        .backdrop_style(
                            Style::new()
                                .transform_bg(ColorTransform::tint(Color::Rgb(16, 28, 64), 0.4)),
                        )
                        .child(Text::new("Modal over tint backdrop")),
                );
            }
            StackScenario::FullTintBackdropModal => {
                root = root.child(
                    Modal::new()
                        .border(false)
                        .chrome(crate::style::OverlayChrome::soft())
                        .width(Length::Px(30))
                        .frame_style(Style::new().bg(Color::Rgb(24, 28, 38)))
                        .backdrop_style(Style::new().tint_by(Color::Rgb(0, 0, 0), 0.6))
                        .child(Text::new("Commands")),
                );
            }
            StackScenario::FullDimBackdropModal => {
                root = root.child(
                    Modal::new()
                        .title("DimAll")
                        .width(Length::Px(30))
                        .backdrop_style(Style::new().dim_by(0.35))
                        .child(Text::new("Modal dimming fg+bg")),
                );
            }
            StackScenario::CustomBackdropEffectModal => {
                let anim = VisibilityAnimation::new()
                    .enter(TransitionConfig {
                        duration: Duration::from_millis(200),
                        easing: Easing::Linear,
                    })
                    .effect(|_| VisualEffect::Custom(Arc::new(BackdropReaderEffect)));
                root = root.child(
                    Modal::new()
                        .title("Custom")
                        .width(Length::Px(30))
                        .animation(anim)
                        .backdrop_style(Style::new().transform_bg(ColorTransform::dim(0.35)))
                        .child(Text::new("Custom backdrop reader")),
                );
            }
            StackScenario::TranslucentAlphaModal => {
                root = root.child(
                    Modal::new()
                        .title("Glass")
                        .width(Length::Px(30))
                        .frame_style(Style::new().bg(Paint::Alpha {
                            color: Color::Rgb(30, 40, 60),
                            alpha: 180,
                        }))
                        .child(Text::new("Translucent surface")),
                );
            }
            StackScenario::TransparentRootModal
            | StackScenario::UncoloredTextOnTransparentRootModal => {
                let text = Style::new().bg(Color::Rgb(30, 40, 60));
                let text = match self.scenario {
                    StackScenario::TransparentRootModal => text.fg(Color::White),
                    _ => text.fg(Color::Reset),
                };
                root = root.child(
                    Modal::new()
                        .width(Length::Percent(100))
                        .height(Length::Percent(100))
                        .border(false)
                        .frame_style(Style::new().bg(Color::Transparent))
                        .chrome(crate::style::OverlayChrome::soft())
                        .child(Text::new("Card").style(text)),
                );
            }
            StackScenario::DimAllModalUnderTwoSolidToasts => {
                root = root.child(
                    Modal::new()
                        .title("DimAll")
                        .width(Length::Px(30))
                        .backdrop_style(Style::new().dim_by(0.35))
                        .child(Text::new("Modal below toasts")),
                );
            }
            StackScenario::OpaqueModalUnderDimAllModal => {
                root = root
                    .child(
                        Modal::new()
                            .title("Lower opaque")
                            .width(Length::Px(36))
                            .child(Text::new("Lower modal")),
                    )
                    .child(
                        Modal::new()
                            .title("Upper dim")
                            .width(Length::Px(26))
                            .backdrop_style(Style::new().dim_by(0.4))
                            .child(Text::new("Upper modal reads below")),
                    );
            }
            StackScenario::OpaqueModalUnderDimBgModal => {
                root = root
                    .child(
                        Modal::new()
                            .title("Lower opaque")
                            .width(Length::Px(36))
                            .frame_style(Style::new().bg(Color::Rgb(24, 34, 48)).fg(Color::White))
                            .child(Text::new("Lower modal")),
                    )
                    .child(
                        Modal::new()
                            .title("Upper dim bg")
                            .width(Length::Px(26))
                            .backdrop_style(Style::new().transform_bg(ColorTransform::dim(0.4)))
                            .child(Text::new("Upper modal dims lower")),
                    );
            }
            StackScenario::SolidPopover => {
                let popup = Frame::new()
                    .title("Popover")
                    .border(true)
                    .style(Style::new().bg(Color::Rgb(25, 35, 50)).fg(Color::White))
                    .width(Length::Px(26))
                    .child(
                        Button::new("Tap me")
                            .on_click(ctx.link().callback(|_| ()))
                            .automation_id("pop-btn"),
                    );
                return VStack::new()
                    .style(Style::new().bg(Color::Rgb(18, 24, 34)).fg(Color::White))
                    .child(Text::new(format!("clicked={}", self.clicked)))
                    .child(
                        Popover::new()
                            .trigger(Button::new("Trigger"))
                            .content(popup)
                            .open(true),
                    )
                    .into();
            }
        }
        root.into()
    }
}

#[test]
fn merge_first_and_surface_limits_flatten_to_single_surface() {
    let cases = [
        (StackScenario::DimBackdropModal, 16, 2),
        (StackScenario::SpotlightBackdropModal, 16, 2),
        (StackScenario::SpotlightOverModal, 16, 2),
        (StackScenario::TintBackdropModal, 16, 2),
        (StackScenario::FullTintBackdropModal, 16, 2),
        (StackScenario::FullDimBackdropModal, 16, 2),
        (StackScenario::CustomBackdropEffectModal, 16, 1),
        (StackScenario::TranslucentAlphaModal, 16, 2),
        (StackScenario::TransparentRootModal, 16, 2),
        // Its text takes the color of the text it covers, which a surface cannot say.
        (StackScenario::UncoloredTextOnTransparentRootModal, 16, 1),
        (StackScenario::DimAllModalUnderTwoSolidToasts, 16, 4),
        (StackScenario::DimAllModalUnderTwoSolidToasts, 2, 2),
        (StackScenario::OpaqueModalUnderDimAllModal, 16, 3),
        (StackScenario::OpaqueModalUnderDimBgModal, 16, 3),
        (StackScenario::SolidPopover, 16, 2),
    ];

    for (scenario, max_surfaces, expected_surfaces) in cases {
        let mut single = make_host(ScenarioApp::new(scenario), 80, 24, 1);
        let mut multi = make_host(ScenarioApp::new(scenario), 80, 24, max_surfaces);

        let single_flat = drive_to_rest(&mut single);
        assert_eq!(multi.advance().unwrap(), Wait::Now);
        let frame = multi.frame().unwrap().expect("scenario frame");
        assert_eq!(
            frame.surfaces.len(),
            expected_surfaces,
            "unexpected surface count for max_surfaces={max_surfaces}"
        );
        if matches!(scenario, StackScenario::SpotlightBackdropModal) {
            let modal = &frame.surfaces[1];
            assert!(modal.corner_radius > 0.0);
            assert!(modal.shadow.is_some());
            assert!(modal.backdrop.is_none(), "the base already carries the dim");
        }
        if matches!(scenario, StackScenario::FullTintBackdropModal) {
            let modal = &frame.surfaces[1];
            assert!(modal.corner_radius > 0.0 && modal.shadow.is_some());
        }
        if matches!(scenario, StackScenario::TransparentRootModal) {
            let modal = &frame.surfaces[1];
            assert_eq!(modal.corner_radius, 0.0);
            assert!(modal.shadow.is_none(), "it would darken what shows through");
        }
        let multi_flat = flatten_frame(&frame);
        let generation = frame.generation;
        drop(frame);
        multi.presented(generation, PresentOutcome::Presented);
        assert_eq!(multi_flat, single_flat);
        if matches!(scenario, StackScenario::SpotlightBackdropModal) {
            let spotlit_cell = &multi_flat.cells[usize::from(multi_flat.width) + 1];
            let dimmed_cell = &multi_flat.cells[usize::from(multi_flat.width) * 2 + 1];
            assert_eq!(spotlit_cell.bg, Color::Rgb(120, 80, 40));
            assert_ne!(dimmed_cell.bg, Color::Rgb(18, 24, 34));
        }
    }
}

#[test]
fn pointer_hit_testing_routes_through_tui_lipan_for_split_popover() {
    let mut app = make_host(ScenarioApp::new(StackScenario::SolidPopover), 80, 24, 16);
    assert_eq!(app.advance().unwrap(), Wait::Now);
    let button_pos = {
        let frame = app.frame().unwrap().expect("popover frame");
        assert_eq!(frame.surfaces.len(), 2);
        let pop = &frame.surfaces[1];
        let cw = i32::try_from(CELL.width).unwrap();
        let ch = i32::try_from(CELL.height).unwrap();
        let mut found = None;
        for (y, row) in pop.cells.rows().enumerate() {
            let line: String = row.map(|c| c.symbol()).collect();
            if let Some(col) = line.find("Tap") {
                found = Some((
                    (pop.origin.x / cw + col as i32) as u16,
                    (pop.origin.y / ch + y as i32) as u16,
                ));
                break;
            }
        }
        let generation = frame.generation;
        drop(frame);
        app.presented(generation, PresentOutcome::Presented);
        found.expect("Tap me button visible on popover surface")
    };

    let (x, y) = button_pos;
    app.dispatch(HostEvent::Pointer(HostPointer::new(
        HostPointerKind::Down(MouseButton::Left),
        x,
        y,
    )));
    app.dispatch(HostEvent::Pointer(HostPointer::new(
        HostPointerKind::Up(MouseButton::Left),
        x,
        y,
    )));
    let flat = drive_to_rest(&mut app);
    let top_row: String = flat.cells[..usize::from(flat.width) * 2]
        .iter()
        .map(|c| c.symbol.as_str())
        .collect();
    assert!(
        top_row.contains("clicked=true"),
        "expected click on split popover button to route into tui-lipan, got: {top_row}"
    );
}

#[test]
fn not_presented_and_lost_preserve_overlay_surface_damage() {
    let mut app = make_host(PaletteApp, 80, 24, 16);
    let _ = drive_to_rest(&mut app);

    app.dispatch(key_event(KeyCode::Char('p')));
    assert_eq!(app.advance().unwrap(), Wait::Now);
    {
        let frame = app.frame().unwrap().expect("open");
        assert_eq!(frame.surfaces.len(), 2);
        let generation = frame.generation;
        drop(frame);
        app.presented(generation, PresentOutcome::NotPresented);
    }

    // Re-requested frame still carries the overlay and its full damage.
    {
        let frame = app.frame().unwrap().expect("re-emitted after NotPresented");
        assert_eq!(frame.surfaces.len(), 2);
        assert_eq!(frame.surfaces[1].damage, Damage::Full);
        let generation = frame.generation;
        drop(frame);
        app.presented(generation, PresentOutcome::Presented);
    }

    // Typing then reporting Lost forces Full damage on BOTH surface 0 and surface 1.
    app.dispatch(key_event(KeyCode::Char('s')));
    assert_eq!(app.advance().unwrap(), Wait::Now);
    {
        let frame = app.frame().unwrap().expect("typed");
        let generation = frame.generation;
        drop(frame);
        app.presented(generation, PresentOutcome::Lost);
    }
    assert_eq!(app.advance().unwrap(), Wait::Now);
    {
        let frame = app.frame().unwrap().expect("recovered after Lost");
        assert_eq!(frame.surfaces.len(), 2);
        assert_eq!(frame.surfaces[0].damage, Damage::Full);
        assert_eq!(frame.surfaces[1].damage, Damage::Full);
        let generation = frame.generation;
        drop(frame);
        app.presented(generation, PresentOutcome::Presented);
    }
}

// --- Sub-cell slide + host-composited opacity fade ---

struct FadeSlideModalApp;

#[derive(Default)]
struct FadeSlideState {
    open: bool,
}

enum FadeSlideMsg {
    Toggle,
    Close,
}

impl Component for FadeSlideModalApp {
    type Message = FadeSlideMsg;
    type Properties = ();
    type State = FadeSlideState;

    fn create_state(&self, _: &()) -> FadeSlideState {
        FadeSlideState::default()
    }

    fn update(&mut self, msg: FadeSlideMsg, ctx: &mut Context<Self>) -> Update {
        match msg {
            FadeSlideMsg::Toggle => ctx.state.open = !ctx.state.open,
            FadeSlideMsg::Close => ctx.state.open = false,
        }
        Update::render()
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        if key.code == KeyCode::Char('m') && key.mods == KeyMods::NONE {
            ctx.link().send(FadeSlideMsg::Toggle);
            return KeyUpdate::handled(Update::render());
        }
        KeyUpdate::unhandled(Update::none())
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let mut root = ZStack::new().child(
            VStack::new()
                .style(Style::new().bg(Color::Rgb(16, 20, 28)).fg(Color::White))
                .padding(1)
                .child(Text::new(
                    "Host fade + sub-cell slide background\n".repeat(12),
                )),
        );
        if ctx.state.open {
            let anim = VisibilityAnimation::new()
                .enter(TransitionConfig {
                    duration: Duration::from_millis(200),
                    easing: Easing::Linear,
                })
                .exit(TransitionConfig {
                    duration: Duration::from_millis(200),
                    easing: Easing::Linear,
                })
                .slide(0.0, 0.5);
            let modal: Element = Modal::new()
                .title("Animated Modal")
                .width(Length::Px(36))
                .animation(anim)
                .on_close(ctx.link().callback(|_| FadeSlideMsg::Close))
                .child(Text::new("Fades on GPU and slides by pixels"))
                .into();
            root = root.child(modal.key("fade-slide-modal"));
        }
        root.into()
    }
}

#[test]
fn fading_and_sliding_modal_uses_host_opacity_and_subcell_origin_with_zero_cell_damage() {
    let mut single = make_host(FadeSlideModalApp, 80, 24, 1);
    let mut multi = make_host(FadeSlideModalApp, 80, 24, 16);
    assert_eq!(drive_to_rest(&mut single), drive_to_rest(&mut multi));

    single.dispatch(key_event(KeyCode::Char('m')));
    multi.dispatch(key_event(KeyCode::Char('m')));
    let _ = single.advance().unwrap();
    let _ = present_next(&mut single);
    let _ = multi.advance().unwrap();
    let _ = present_next(&mut multi);

    let ch = i32::try_from(CELL.height).unwrap();
    let mut modal_id = None;
    let mut saw_partial_opacity = false;
    let mut saw_subcell_origin = false;
    let mut zero_damage_enter_frames = 0usize;
    for _ in 0..8 {
        single.advance_clock(Duration::from_millis(24));
        multi.advance_clock(Duration::from_millis(24));
        let _ = single.advance().unwrap();
        let _ = present_next(&mut single);
        if multi.advance().unwrap() == Wait::Now
            && let Some(frame) = multi.frame().unwrap()
        {
            if frame.surfaces.len() == 2 {
                assert_eq!(frame.surfaces[0].damage, Damage::Rows(&[]));
                let modal = &frame.surfaces[1];
                if let Some(expected_id) = modal_id {
                    assert_eq!(modal.id, expected_id);
                    assert_eq!(
                        modal.damage,
                        Damage::Rows(&[]),
                        "enter fade/slide frame should not re-damage overlay cells"
                    );
                    zero_damage_enter_frames += 1;
                } else {
                    modal_id = Some(modal.id);
                }
                if modal.opacity > 0.0 && modal.opacity < 1.0 {
                    saw_partial_opacity = true;
                }
                if modal.origin.y % ch != 0 {
                    saw_subcell_origin = true;
                }
            }
            let generation = frame.generation;
            drop(frame);
            multi.presented(generation, PresentOutcome::Presented);
        }
    }
    assert!(
        saw_partial_opacity,
        "expected host-composited partial opacity"
    );
    assert!(
        saw_subcell_origin,
        "expected sub-cell pixel origin during slide"
    );
    assert!(
        zero_damage_enter_frames >= 3,
        "expected multiple zero-damage enter motion frames, got {zero_damage_enter_frames}"
    );

    // At rest after enter finishes: opacity == 1.0, cell-aligned, matches single-surface frame.
    single.advance_clock(Duration::from_millis(200));
    multi.advance_clock(Duration::from_millis(200));
    let single_open = drive_to_rest(&mut single);
    assert_eq!(multi.advance().unwrap(), Wait::Now);
    let multi_open = {
        let frame = multi.frame().unwrap().expect("settled open");
        assert_eq!(frame.surfaces.len(), 2);
        let modal = &frame.surfaces[1];
        assert_eq!(modal.id, modal_id.unwrap());
        assert!((modal.opacity - 1.0).abs() <= f32::EPSILON);
        assert_eq!(modal.origin.y % ch, 0);
        assert_eq!(modal.damage, Damage::Rows(&[]));
        let flat = flatten_frame(&frame);
        let generation = frame.generation;
        drop(frame);
        multi.presented(generation, PresentOutcome::Presented);
        flat
    };
    assert_eq!(multi_open, single_open);
    assert!(
        multi.surface_motion_draws_for_test() > 0,
        "expected modal fade/slide frames to skip cell repaint via surface-motion fast path"
    );

    // Close modal: fades and slides out with zero cell damage on both surfaces.
    single.dispatch(key_event(KeyCode::Esc));
    multi.dispatch(key_event(KeyCode::Esc));
    let _ = single.advance().unwrap();
    let _ = present_next(&mut single);
    let _ = multi.advance().unwrap();
    let _ = present_next(&mut multi);

    let mut zero_damage_exit_frames = 0usize;
    for _ in 0..8 {
        single.advance_clock(Duration::from_millis(24));
        multi.advance_clock(Duration::from_millis(24));
        let _ = single.advance().unwrap();
        let _ = present_next(&mut single);
        if multi.advance().unwrap() == Wait::Now
            && let Some(frame) = multi.frame().unwrap()
        {
            assert_eq!(frame.surfaces[0].damage, Damage::Rows(&[]));
            if frame.surfaces.len() == 2 {
                assert_eq!(frame.surfaces[1].id, modal_id.unwrap());
                assert_eq!(frame.surfaces[1].damage, Damage::Rows(&[]));
                zero_damage_exit_frames += 1;
            }
            let generation = frame.generation;
            drop(frame);
            multi.presented(generation, PresentOutcome::Presented);
        }
    }
    assert!(
        zero_damage_exit_frames >= 3,
        "expected multiple zero-damage exit motion frames, got {zero_damage_exit_frames}"
    );

    // Settled after exit: back to 1 surface matching single-surface frame.
    single.advance_clock(Duration::from_millis(200));
    multi.advance_clock(Duration::from_millis(200));
    let _ = single.advance().unwrap();
    let single_closed = present_next(&mut single);
    let _ = multi.advance().unwrap();
    let multi_closed = present_next(&mut multi);
    if let (Some(a), Some(b)) = (single_closed, multi_closed) {
        assert_eq!(b, a);
    }
}

struct BackdropAnimApp {
    spotlight: bool,
}

#[derive(Default)]
struct BackdropAnimState {
    open: bool,
}

enum BackdropAnimMsg {
    Toggle,
}

impl Component for BackdropAnimApp {
    type Message = BackdropAnimMsg;
    type Properties = ();
    type State = BackdropAnimState;

    fn create_state(&self, _: &()) -> BackdropAnimState {
        BackdropAnimState::default()
    }

    fn update(&mut self, _: BackdropAnimMsg, ctx: &mut Context<Self>) -> Update {
        ctx.state.open = !ctx.state.open;
        Update::render()
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        if key.code == KeyCode::Char('m') && key.mods == KeyMods::NONE {
            ctx.link().send(BackdropAnimMsg::Toggle);
            return KeyUpdate::handled(Update::render());
        }
        KeyUpdate::unhandled(Update::none())
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let mut root = ZStack::new().child(
            VStack::new()
                .style(
                    Style::new()
                        .bg(Color::Rgb(18, 24, 34))
                        .fg(Color::Rgb(220, 224, 230)),
                )
                .padding(1)
                .child(Text::new("Agent").key("agent"))
                .child(Text::new(
                    "Live application content beneath picker\n".repeat(8),
                )),
        );
        if ctx.state.open {
            let anim = VisibilityAnimation::new()
                .enter(TransitionConfig {
                    duration: Duration::from_millis(400),
                    easing: Easing::EaseOutQuad,
                })
                .exit(TransitionConfig {
                    duration: Duration::from_millis(300),
                    easing: Easing::EaseInQuad,
                });
            let modal: Element = Modal::new()
                .title("Picker")
                .spotlight(self.spotlight.then_some(Key::from("agent")))
                .width(Length::Px(44))
                .animation(anim)
                .backdrop_style(Style::new().transform_bg(ColorTransform::dim(0.35)))
                .on_close(ctx.link().callback(|_| BackdropAnimMsg::Toggle))
                .child(Text::new("Dimmed backdrop modal"))
                .into();
            root = root.child(modal.key("picker"));
        }
        root.into()
    }
}

#[test]
fn spotlight_dim_tracks_the_split_dialog_through_its_fade() {
    let mut app = make_host(BackdropAnimApp { spotlight: true }, 80, 24, 2);
    let initial = drive_to_rest(&mut app);
    app.dispatch(key_event(KeyCode::Char('m')));
    app.advance().unwrap();
    let _ = present_next(&mut app);

    let mut previous = initial.cells[0].bg;
    for ms in [80, 100, 240] {
        app.advance_clock(Duration::from_millis(ms));
        assert_eq!(app.advance().unwrap(), Wait::Now);
        let frame = app.frame().unwrap().unwrap();
        assert_eq!(frame.surfaces.len(), 2);
        let flat = flatten_frame(&frame);
        assert_eq!(flat.cells[81], initial.cells[81], "agent stays lit");
        assert_ne!(flat.cells[0].bg, previous, "dim must follow the fade");
        previous = flat.cells[0].bg;
        let generation = frame.generation;
        drop(frame);
        app.presented(generation, PresentOutcome::Presented);
    }
}

#[test]
fn compositable_dim_backdrop_animates_without_damaging_cells() {
    let mut single = make_host(BackdropAnimApp { spotlight: false }, 80, 24, 1);
    let mut multi = make_host(BackdropAnimApp { spotlight: false }, 80, 24, 16);
    assert_eq!(drive_to_rest(&mut single), drive_to_rest(&mut multi));

    single.dispatch(key_event(KeyCode::Char('m')));
    multi.dispatch(key_event(KeyCode::Char('m')));
    let _ = single.advance().unwrap();
    let _ = present_next(&mut single);
    let _ = multi.advance().unwrap();
    let _ = present_next(&mut multi);

    let mut enter_dim_steps = Vec::new();
    for _ in 0..8 {
        single.advance_clock(Duration::from_millis(48));
        multi.advance_clock(Duration::from_millis(48));
        let _ = single.advance().unwrap();
        let _ = present_next(&mut single);
        if multi.advance().unwrap() == Wait::Now
            && let Some(frame) = multi.frame().unwrap()
        {
            assert_eq!(frame.surfaces.len(), 2);
            assert_eq!(frame.surfaces[0].damage, Damage::Rows(&[]));
            if !enter_dim_steps.is_empty() {
                assert_eq!(frame.surfaces[1].damage, Damage::Rows(&[]));
            }
            if let Some(BackdropTransform::Dim(amount)) = frame.surfaces[1].backdrop {
                enter_dim_steps.push(amount);
            }
            let generation = frame.generation;
            drop(frame);
            multi.presented(generation, PresentOutcome::Presented);
        }
    }
    assert!(enter_dim_steps.len() >= 4);
    assert!(enter_dim_steps.windows(2).all(|w| w[1] > w[0]));

    single.advance_clock(Duration::from_millis(400));
    multi.advance_clock(Duration::from_millis(400));
    let single_open = drive_to_rest(&mut single);
    assert_eq!(multi.advance().unwrap(), Wait::Now);
    let multi_open = {
        let frame = multi.frame().unwrap().expect("settled open");
        assert_eq!(frame.surfaces.len(), 2);
        assert_eq!(frame.surfaces[0].damage, Damage::Rows(&[]));
        assert_eq!(frame.surfaces[1].damage, Damage::Rows(&[]));
        assert_eq!(
            frame.surfaces[1].backdrop,
            Some(BackdropTransform::Dim(0.35))
        );
        let flat = flatten_frame(&frame);
        let generation = frame.generation;
        drop(frame);
        multi.presented(generation, PresentOutcome::Presented);
        flat
    };
    assert_eq!(multi_open, single_open);
    assert!(
        multi.surface_motion_draws_for_test() > 0,
        "expected modal fade/slide frames to skip cell repaint via surface-motion fast path"
    );

    single.dispatch(key_event(KeyCode::Esc));
    multi.dispatch(key_event(KeyCode::Esc));
    let _ = single.advance().unwrap();
    let _ = present_next(&mut single);
    let _ = multi.advance().unwrap();
    let _ = present_next(&mut multi);

    let mut exit_dim_steps = Vec::new();
    for _ in 0..8 {
        single.advance_clock(Duration::from_millis(36));
        multi.advance_clock(Duration::from_millis(36));
        let _ = single.advance().unwrap();
        let _ = present_next(&mut single);
        if multi.advance().unwrap() == Wait::Now
            && let Some(frame) = multi.frame().unwrap()
        {
            assert_eq!(frame.surfaces[0].damage, Damage::Rows(&[]));
            if frame.surfaces.len() == 2 {
                assert_eq!(frame.surfaces[1].damage, Damage::Rows(&[]));
                if let Some(BackdropTransform::Dim(amount)) = frame.surfaces[1].backdrop {
                    exit_dim_steps.push(amount);
                }
            }
            let generation = frame.generation;
            drop(frame);
            multi.presented(generation, PresentOutcome::Presented);
        }
    }
    assert!(exit_dim_steps.len() >= 4);
    assert!(exit_dim_steps.windows(2).all(|w| w[1] < w[0]));
}

fn pixel_scroll_event(col: u16, row: u16, x: f64, y: f64) -> HostEvent {
    HostEvent::Scroll(HostScroll::new(ScrollDelta::Pixels { x, y }, col, row))
}

#[derive(Clone, Copy)]
enum ScrollWidgetKind {
    ScrollView,
    List,
    DocumentView,
    TextArea,
}

struct ScrollViewsTestApp {
    kind: ScrollWidgetKind,
}

impl Component for ScrollViewsTestApp {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, (): &()) {}

    fn update(&mut self, (): (), _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        let content: Element = match self.kind {
            ScrollWidgetKind::ScrollView => ScrollView::new()
                .border(true)
                .children((0..40).map(|i| {
                    Text::new(format!(
                        "ScrollView line {i:02} — wide text for horizontal pixel scroll checking"
                    ))
                    .into()
                }))
                .into(),
            ScrollWidgetKind::List => List::new()
                .border(true)
                .items((0..40).map(|i| ListItem::new(format!("List item {i:02}"))))
                .into(),
            ScrollWidgetKind::DocumentView => {
                let text = (0..40)
                    .map(|i| {
                        format!(
                            "Document line {i:02}: alpha beta gamma delta epsilon zeta eta theta iota"
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                DocumentView::new(text)
                    .border(true)
                    .line_numbers(true)
                    .wrap(false)
                    .h_scrollbar(true)
                    .into()
            }
            ScrollWidgetKind::TextArea => {
                let text = (0..40)
                    .map(|i| {
                        format!(
                            "Editor line {i:02}: fn main() {{ println!(\"pixel scroll {i}\"); }} // wide"
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                TextArea::new(text)
                    .border(true)
                    .line_numbers(true)
                    .wrap(false)
                    .h_scrollbar(true)
                    .into()
            }
        };
        VStack::new()
            .child(Text::new("Header chrome"))
            .child(content)
            .into()
    }
}

#[test]
fn pixel_scroll_moves_surface_origin_with_zero_cell_damage_and_settles_on_all_scroll_views() {
    for kind in [
        ScrollWidgetKind::ScrollView,
        ScrollWidgetKind::List,
        ScrollWidgetKind::DocumentView,
        ScrollWidgetKind::TextArea,
    ] {
        let mut multi = make_host(ScrollViewsTestApp { kind }, 50, 14, 16);
        let initial_flat = drive_to_rest(&mut multi);
        assert_eq!(multi.advance().unwrap(), Wait::Idle);

        // Step 1: -6 px (< half of 20 px cell height) promotes a clipped scroll surface.
        multi.dispatch(pixel_scroll_event(10, 5, 0.0, -6.0));
        assert_eq!(multi.advance().unwrap(), Wait::Now);
        let (clip_y, scroll_id) = {
            let frame = multi.frame().unwrap().expect("first pixel scroll frame");
            assert_eq!(frame.surfaces.len(), 2, "scroll view must split on host");
            assert_eq!(frame.surfaces[0].damage, Damage::Rows(&[]));
            let scroll = &frame.surfaces[1];
            assert_eq!(scroll.origin.y, scroll.clip.y - 6);
            assert!(scroll.clip.height > 0);
            let bottom_row: String = scroll
                .cells
                .row(scroll.cells.height() - 1)
                .map(|c| c.symbol())
                .collect();
            assert!(
                !bottom_row.trim().is_empty(),
                "overscanned bottom row must be painted so peeking content is visible"
            );
            let res = (scroll.clip.y, scroll.id);
            let gen_id = frame.generation;
            drop(frame);
            multi.presented(gen_id, PresentOutcome::Presented);
            res
        };

        // Step 2: -8 px more (total -14 px, >= half a cell) moves origin with 0 cell damage.
        multi.dispatch(pixel_scroll_event(10, 5, 0.0, -8.0));
        assert_eq!(multi.advance().unwrap(), Wait::Now);
        {
            let frame = multi.frame().unwrap().expect("second pixel scroll frame");
            assert_eq!(frame.surfaces.len(), 2);
            assert_eq!(frame.surfaces[1].id, scroll_id);
            assert_eq!(frame.surfaces[0].damage, Damage::Rows(&[]));
            assert_eq!(frame.surfaces[1].damage, Damage::Rows(&[]));
            assert_eq!(frame.surfaces[1].origin.y, clip_y - 14);
            let gen_id = frame.generation;
            drop(frame);
            multi.presented(gen_id, PresentOutcome::Presented);
        }

        // Step 3: reversing +2 px smoothly moves to -12 px instead of jumping to +2 px.
        multi.dispatch(pixel_scroll_event(10, 5, 0.0, 2.0));
        assert_eq!(multi.advance().unwrap(), Wait::Now);
        {
            let frame = multi.frame().unwrap().expect("reversed pixel scroll frame");
            assert_eq!(frame.surfaces.len(), 2);
            assert_eq!(frame.surfaces[0].damage, Damage::Rows(&[]));
            assert_eq!(frame.surfaces[1].damage, Damage::Rows(&[]));
            assert_eq!(frame.surfaces[1].origin.y, clip_y - 12);
            let gen_id = frame.generation;
            drop(frame);
            multi.presented(gen_id, PresentOutcome::Presented);
        }

        // Pause 90 ms to enter settle; ease-out frames move origin toward -20 px with 0 cell damage.
        multi.advance_clock(Duration::from_millis(95));
        let _ = multi.advance().unwrap();
        let mut settle_ys = Vec::new();
        let mut settled_flat = None;
        for _ in 0..12 {
            multi.advance_clock(Duration::from_millis(20));
            if multi.advance().unwrap() == Wait::Now
                && let Some(frame) = multi.frame().unwrap()
            {
                if frame.surfaces.len() == 2 {
                    assert_eq!(frame.surfaces[0].damage, Damage::Rows(&[]));
                    assert_eq!(frame.surfaces[1].damage, Damage::Rows(&[]));
                    settle_ys.push(frame.surfaces[1].origin.y);
                } else {
                    settled_flat = Some(flatten_frame(&frame));
                }
                let gen_id = frame.generation;
                drop(frame);
                multi.presented(gen_id, PresentOutcome::Presented);
            }
        }
        assert!(
            !settle_ys.is_empty() && settle_ys.windows(2).all(|w| w[1] <= w[0]),
            "settle must ease monotonically toward the next cell boundary: {settle_ys:?}"
        );
        assert!(
            multi.surface_motion_draws_for_test() > 0,
            "expected pixel scroll + settle frames to skip cell repaint via surface-motion fast path"
        );

        // Once settled, scroll surface drops, app is idle, and frame matches a 1-row cell scroll.
        let settled_flat = settled_flat.unwrap_or_else(|| {
            multi.advance_clock(Duration::from_millis(200));
            drive_to_rest(&mut multi)
        });
        assert_eq!(multi.advance().unwrap(), Wait::Idle);
        assert_ne!(settled_flat, initial_flat, "must commit 1-row scroll");

        let mut single = make_host(ScrollViewsTestApp { kind }, 50, 14, 1);
        let _ = drive_to_rest(&mut single);
        single.dispatch(pixel_scroll_event(10, 5, 0.0, -20.0));
        let expected_flat = drive_to_rest(&mut single);
        assert_eq!(
            settled_flat, expected_flat,
            "settled pixel scroll must match single-surface 1-row scroll cell for cell"
        );
    }
}

struct GlassScrollModalApp {
    glass: bool,
}

impl Component for GlassScrollModalApp {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, (): &()) {}

    fn update(&mut self, (): (), _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        let panel = Color::Rgb(30, 40, 60);
        let panel = Paint::from_color_alpha(panel, if self.glass { 0.7 } else { 1.0 });
        let list = ScrollView::new()
            .children((0..40).map(|i| Text::new(format!("Modal line {i:02}")).into()));
        ZStack::new()
            .child(Text::new("base"))
            .child(
                Modal::new()
                    .width(Length::Px(30))
                    .height(Length::Px(10))
                    .frame_style(Style::new().bg(panel))
                    .child(list),
            )
            .into()
    }
}

#[test]
fn pixel_scroll_stays_in_a_glass_dialog() {
    // A viewport on its own surface would hide what the glass lets through.
    for (glass, surfaces) in [(false, 3), (true, 2)] {
        let mut hosted = make_host(GlassScrollModalApp { glass }, 50, 14, 16);
        drive_to_rest(&mut hosted);
        hosted.dispatch(pixel_scroll_event(25, 7, 0.0, -6.0));
        let _ = hosted.advance().unwrap();
        let split = match hosted.frame().unwrap() {
            Some(frame) => frame.surfaces.len(),
            // Nothing moved: the dialog waits for a whole row.
            None => 2,
        };
        assert_eq!(split, surfaces, "glass: {glass}");
    }
}

#[test]
fn pixel_scroll_below_half_cell_settles_back_to_zero_without_scrolling() {
    let mut multi = make_host(
        ScrollViewsTestApp {
            kind: ScrollWidgetKind::List,
        },
        50,
        14,
        16,
    );
    let initial_flat = drive_to_rest(&mut multi);

    multi.dispatch(pixel_scroll_event(10, 5, 0.0, -6.0));
    assert_eq!(multi.advance().unwrap(), Wait::Now);
    let frame = multi.frame().unwrap().expect("pixel scroll frame");
    assert_eq!(frame.surfaces.len(), 2);
    let gen_id = frame.generation;
    drop(frame);
    multi.presented(gen_id, PresentOutcome::Presented);

    multi.advance_clock(Duration::from_millis(300));
    let settled_flat = drive_to_rest(&mut multi);
    assert_eq!(multi.advance().unwrap(), Wait::Idle);
    assert_eq!(settled_flat, initial_flat);
}

#[test]
fn horizontal_pixel_scroll_pins_gutter_on_document_view_and_text_area() {
    for kind in [ScrollWidgetKind::DocumentView, ScrollWidgetKind::TextArea] {
        let mut multi = make_host(ScrollViewsTestApp { kind }, 50, 14, 16);
        let _ = drive_to_rest(&mut multi);

        // Vertical scroll includes the gutter (clip.x starts right inside the 1-cell border).
        multi.dispatch(pixel_scroll_event(20, 5, 0.0, -4.0));
        assert_eq!(multi.advance().unwrap(), Wait::Now);
        let v_clip_x = {
            let frame = multi.frame().unwrap().expect("v-scroll");
            assert_eq!(frame.surfaces.len(), 2);
            let x = frame.surfaces[1].clip.x;
            let gen_id = frame.generation;
            drop(frame);
            multi.presented(gen_id, PresentOutcome::Presented);
            x
        };
        multi.advance_clock(Duration::from_millis(300));
        let _ = drive_to_rest(&mut multi);

        // Horizontal scroll pins the line-number gutter on surface 0 (clip.x is shifted right).
        multi.dispatch(pixel_scroll_event(20, 5, -4.0, 0.0));
        assert_eq!(multi.advance().unwrap(), Wait::Now);
        let frame = multi.frame().unwrap().expect("h-scroll");
        assert_eq!(frame.surfaces.len(), 2);
        assert!(
            frame.surfaces[1].clip.x > v_clip_x,
            "horizontal scroll clip.x ({}) must sit right of gutter (v_clip_x={v_clip_x})",
            frame.surfaces[1].clip.x
        );
        assert_eq!(frame.surfaces[1].origin.x, frame.surfaces[1].clip.x - 4);
        let gen_id = frame.generation;
        drop(frame);
        multi.presented(gen_id, PresentOutcome::Presented);
    }
}

struct ZStackOccludedScrollApp;

impl Component for ZStackOccludedScrollApp {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, (): &()) {}

    fn update(&mut self, (): (), _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        ZStack::new()
            .child(
                ScrollView::new()
                    .border(true)
                    .children((0..30).map(|i| Text::new(format!("Row {i}")).into())),
            )
            .child(
                VStack::new()
                    .padding(2)
                    .child(Text::new("Floating badge painted later")),
            )
            .into()
    }
}

#[test]
fn zstack_later_overlapping_sibling_keeps_scroll_view_merged() {
    let mut multi = make_host(ZStackOccludedScrollApp, 40, 12, 16);
    let _ = drive_to_rest(&mut multi);

    multi.dispatch(pixel_scroll_event(10, 5, 0.0, -6.0));
    if multi.advance().unwrap() == Wait::Now
        && let Some(frame) = multi.frame().unwrap()
    {
        assert_eq!(
            frame.surfaces.len(),
            1,
            "scroll view overlapped by a later ZStack sibling must stay merged on surface 0"
        );
        let gen_id = frame.generation;
        drop(frame);
        multi.presented(gen_id, PresentOutcome::Presented);
    }
}

#[cfg(feature = "terminal")]
mod pane_motion_tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;
    use crate::widgets::{Terminal, TerminalScreen, TerminalScreenHandle, TerminalViewport};

    struct AnimatedPanesApp {
        left_screen: Rc<RefCell<TerminalScreen>>,
        right_screen: Rc<RefCell<TerminalScreen>>,
        left_resizes: Rc<RefCell<Vec<TerminalViewport>>>,
        right_resizes: Rc<RefCell<Vec<TerminalViewport>>>,
    }

    #[derive(Default)]
    struct AnimatedPanesState {
        swapped: bool,
        wide_right: bool,
        instant: bool,
    }

    enum PaneMsg {
        Swap,
        ToggleRatio,
        Stop,
    }

    impl Component for AnimatedPanesApp {
        type Message = PaneMsg;
        type Properties = ();
        type State = AnimatedPanesState;

        fn create_state(&self, (): &()) -> AnimatedPanesState {
            AnimatedPanesState::default()
        }

        fn update(&mut self, msg: PaneMsg, ctx: &mut Context<Self>) -> Update {
            match msg {
                PaneMsg::Swap => ctx.state.swapped = !ctx.state.swapped,
                PaneMsg::ToggleRatio => ctx.state.wide_right = !ctx.state.wide_right,
                PaneMsg::Stop => ctx.state.instant = true,
            }
            Update::render()
        }

        fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
            match key.code {
                KeyCode::Char('s') => {
                    ctx.link().send(PaneMsg::Swap);
                    KeyUpdate::handled(Update::render())
                }
                KeyCode::Char('r') => {
                    ctx.link().send(PaneMsg::ToggleRatio);
                    KeyUpdate::handled(Update::render())
                }
                KeyCode::Char('d') => {
                    ctx.link().send(PaneMsg::Stop);
                    KeyUpdate::handled(Update::render())
                }
                _ => KeyUpdate::unhandled(Update::none()),
            }
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            let transition = TransitionConfig {
                duration: if ctx.state.instant {
                    Duration::ZERO
                } else {
                    Duration::from_millis(240)
                },
                easing: Easing::EaseOutQuad,
            };
            let make_pane = |key: &'static str,
                             title: &'static str,
                             screen: &Rc<RefCell<TerminalScreen>>,
                             log: &Rc<RefCell<Vec<TerminalViewport>>>,
                             width: u16|
             -> Element {
                let log = Rc::clone(log);
                let screen_for_cb = Rc::clone(screen);
                let link = ctx.link().clone();
                Animated::new(
                    Frame::new()
                        .title(title)
                        .border(true)
                        .width(Length::Px(width))
                        .style(Style::new().bg(Color::Rgb(16, 22, 32)))
                        .child(
                            Terminal::new()
                                .screen(TerminalScreenHandle::new(Rc::clone(screen)))
                                .cursor_blinking(false)
                                .on_key(KeyHandler::new(move |ev: KeyEvent| match ev.code {
                                    KeyCode::Char('s') => {
                                        link.send(PaneMsg::Swap);
                                        true
                                    }
                                    KeyCode::Char('r') => {
                                        link.send(PaneMsg::ToggleRatio);
                                        true
                                    }
                                    KeyCode::Char('d') => {
                                        link.send(PaneMsg::Stop);
                                        true
                                    }
                                    _ => false,
                                }))
                                .on_resize(Callback::new(move |vp: TerminalViewport| {
                                    screen_for_cb.borrow_mut().resize(vp.rows, vp.cols);
                                    log.borrow_mut().push(vp);
                                })),
                        ),
                )
                .position_transition(true)
                .size_transition(true)
                .transition(transition)
                .key(key)
            };

            let (w_first, w_second) = if ctx.state.wide_right {
                (26, 54)
            } else {
                (40, 40)
            };
            let (first, second) = if ctx.state.swapped {
                (
                    make_pane(
                        "pane-b",
                        "Pane B",
                        &self.right_screen,
                        &self.right_resizes,
                        w_first,
                    ),
                    make_pane(
                        "pane-a",
                        "Pane A",
                        &self.left_screen,
                        &self.left_resizes,
                        w_second,
                    ),
                )
            } else {
                (
                    make_pane(
                        "pane-a",
                        "Pane A",
                        &self.left_screen,
                        &self.left_resizes,
                        w_first,
                    ),
                    make_pane(
                        "pane-b",
                        "Pane B",
                        &self.right_screen,
                        &self.right_resizes,
                        w_second,
                    ),
                )
            };

            let panes = VStack::new()
                .style(Style::new().bg(Color::Rgb(10, 14, 20)))
                .child(Text::new("Animated panes header"))
                .child(HStack::new().child(first).child(second));
            ZStack::new()
                .child(panes)
                .child(Canvas::new())
                .child(Spacer::new())
                .into()
        }
    }

    type ResizeLog = Rc<RefCell<Vec<TerminalViewport>>>;

    #[test]
    fn zero_duration_stops_existing_pane_motion_at_the_current_target() {
        let (app, _, _, _) = make_panes_app();
        let mut host = make_host(app, 80, 22, 16);
        drive_to_rest(&mut host);
        host.dispatch(key_event(KeyCode::Char('r')));
        assert_eq!(host.advance().unwrap(), Wait::Now);
        let _ = present_next(&mut host);
        host.advance_clock(Duration::from_millis(32));
        assert_eq!(host.advance().unwrap(), Wait::Now);
        let moving = host.frame().unwrap().expect("moving pane frame");
        assert!(moving.surfaces.len() > 1);
        let generation = moving.generation;
        drop(moving);
        host.presented(generation, PresentOutcome::Presented);
        // A live resize disables easing at button down before changing the target.
        host.dispatch(key_event(KeyCode::Char('d')));
        assert_eq!(host.advance().unwrap(), Wait::Now);
        let frame = host.frame().unwrap().expect("instant geometry frame");
        assert_eq!(
            frame.surfaces.len(),
            1,
            "an instant retarget must settle at once"
        );
    }

    struct CornerPane {
        screen: TerminalScreenHandle,
        target: Rect,
    }

    impl Component for CornerPane {
        type Message = ();
        type Properties = ();
        type State = bool;

        fn create_state(&self, (): &()) -> bool {
            false
        }

        fn update(&mut self, (): (), ctx: &mut Context<Self>) -> Update {
            ctx.state = true;
            Update::render()
        }

        fn on_key(&mut self, _: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
            ctx.link().send(());
            KeyUpdate::handled(Update::render())
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            let link = ctx.link().clone();
            let rect = if ctx.state {
                self.target
            } else {
                Rect {
                    x: 8,
                    y: 5,
                    w: 22,
                    h: 12,
                }
            };
            Canvas::new()
                .child_at(
                    Rect {
                        x: 5,
                        y: 3,
                        w: 36,
                        h: 18,
                    },
                    Canvas::new().child_at(
                        rect,
                        Animated::new(
                            Frame::new().border(true).child(
                                Terminal::new()
                                    .screen(self.screen.clone())
                                    .cursor_blinking(false)
                                    .on_key(KeyHandler::new(move |_| {
                                        link.send(());
                                        true
                                    })),
                            ),
                        )
                        .position_transition(true)
                        .size_transition(true)
                        .transition(TransitionConfig {
                            duration: Duration::from_millis(240),
                            easing: Easing::Linear,
                        })
                        .key("corner"),
                    ),
                )
                .into()
        }
    }

    fn corner_host(target: Rect) -> HostedApp<CornerPane> {
        corner_host_with(App::new(), target)
    }

    fn corner_host_with(app: App, target: Rect) -> HostedApp<CornerPane> {
        let screen = Rc::new(RefCell::new(TerminalScreen::new(12, 22, 64)));
        let mut host = make_host_with(
            app,
            CornerPane {
                screen: TerminalScreenHandle::new(screen),
                target,
            },
            48,
            23,
            16,
        );
        drive_to_rest(&mut host);
        host.dispatch(key_event(KeyCode::Char('r')));
        assert_eq!(host.advance().unwrap(), Wait::Now);
        let _ = present_next(&mut host);
        host
    }

    #[test]
    fn moving_pane_outside_a_canvas_retains_its_visible_intersection() {
        let mut host = corner_host(Rect {
            x: -9,
            y: -7,
            w: 22,
            h: 12,
        });
        for _ in 0..4 {
            host.advance_clock(Duration::from_millis(48));
            let _ = host.advance().unwrap();
            if let Some(frame) = host.frame().unwrap() {
                let pane = &frame.surfaces[1];
                if pane.origin.x < 50 && pane.origin.y < 60 {
                    assert_eq!((pane.clip.x, pane.clip.y), (50, 60));
                    assert!(pane.clip.width > 0 && pane.clip.height > 0);
                    return;
                }
                let generation = frame.generation;
                drop(frame);
                host.presented(generation, PresentOutcome::Presented);
            }
        }
        panic!("pane must move partly outside its canvas");
    }

    #[test]
    fn resizing_pane_presents_its_right_and_bottom_borders_at_the_visual_edges() {
        // A cursor trail keeps the frame on one surface, so the pane is painted rather than moved.
        for app in [App::new(), App::new().cursor_trail(CursorTrail::new())] {
            assert_resizing_pane_borders_follow_the_visual_edges(app);
        }
    }

    fn assert_resizing_pane_borders_follow_the_visual_edges(app: App) {
        let mut host = corner_host_with(
            app,
            Rect {
                x: 8,
                y: 5,
                w: 12,
                h: 6,
            },
        );
        host.advance_clock(Duration::from_millis(48));
        assert_eq!(host.advance().unwrap(), Wait::Now);
        let frame = host.frame().unwrap().expect("resize motion frame");
        // One fifth through the transition the old 22×12 frame is now about 20×11.
        let hit = |x: i32, y: i32, glyph: &str| {
            frame
                .surfaces
                .iter()
                .rev()
                .filter(|surface| {
                    x >= surface.clip.x
                        && x < surface.clip.x + surface.clip.width as i32
                        && y >= surface.clip.y
                        && y < surface.clip.y + surface.clip.height as i32
                        && x >= surface.origin.x
                        && y >= surface.origin.y
                })
                .find_map(|surface| {
                    let col = ((x - surface.origin.x) / 10) as u16;
                    let row = ((y - surface.origin.y) / 20) as u16;
                    surface
                        .cells
                        .cell(col, row)
                        .map(|cell| cell.symbol() == glyph)
                })
                .unwrap_or(false)
        };
        assert!(
            hit(325, 210, "│"),
            "the right border should follow the visual edge"
        );
        assert!(
            hit(185, 370, "─"),
            "the bottom border should follow the visual edge"
        );
    }

    fn make_panes_app() -> (
        AnimatedPanesApp,
        Rc<RefCell<TerminalScreen>>,
        ResizeLog,
        ResizeLog,
    ) {
        let left_screen = Rc::new(RefCell::new(TerminalScreen::new(20, 38, 100)));
        left_screen
            .borrow_mut()
            .process_bytes(b"Pane A $ echo hello\r\nhello from A\r\n");
        let right_screen = Rc::new(RefCell::new(TerminalScreen::new(20, 38, 100)));
        right_screen
            .borrow_mut()
            .process_bytes(b"Pane B $ echo world\r\nworld from B\r\n");
        let left_resizes = Rc::new(RefCell::new(Vec::new()));
        let right_resizes = Rc::new(RefCell::new(Vec::new()));
        let app = AnimatedPanesApp {
            left_screen: Rc::clone(&left_screen),
            right_screen,
            left_resizes: Rc::clone(&left_resizes),
            right_resizes: Rc::clone(&right_resizes),
        };
        (app, left_screen, left_resizes, right_resizes)
    }

    #[test]
    fn moving_panes_use_subcell_surfaces_with_zero_damage_and_no_pty_resize() {
        let (app_s, _, _, _) = make_panes_app();
        let (app_m, left_screen, left_resizes, right_resizes) = make_panes_app();
        let mut single = make_host(app_s, 80, 22, 1);
        let mut multi = make_host(app_m, 80, 22, 16);
        single.set_waker(Arc::new(|| {}));
        multi.set_waker(Arc::new(|| {}));

        assert_eq!(drive_to_rest(&mut single), drive_to_rest(&mut multi));
        assert_eq!(left_resizes.borrow().len(), 1);
        assert_eq!(right_resizes.borrow().len(), 1);
        left_resizes.borrow_mut().clear();
        right_resizes.borrow_mut().clear();

        // Trigger swap (pure move: 40x21 <-> 40x21).
        single.dispatch(key_event(KeyCode::Char('s')));
        multi.dispatch(key_event(KeyCode::Char('s')));
        let _ = single.advance().unwrap();
        let _ = present_next(&mut single);
        assert_eq!(multi.advance().unwrap(), Wait::Now);
        {
            let frame = multi.frame().unwrap().expect("initial swap frame");
            assert_eq!(
                frame.surfaces.len(),
                3,
                "both moving panes must promote above surface 0"
            );
            let gen_id = frame.generation;
            drop(frame);
            multi.presented(gen_id, PresentOutcome::Presented);
        }

        let mut saw_mid_motion_output = false;
        let mut subcell_origins = Vec::new();
        for step in 0..8 {
            if step == 4 {
                // Live PTY output arriving mid-motion must update only the moving pane's surface.
                left_screen.borrow_mut().process_bytes(b"mid-motion\r\n");
            }
            single.advance_clock(Duration::from_millis(24));
            multi.advance_clock(Duration::from_millis(24));
            let _ = single.advance().unwrap();
            let _ = present_next(&mut single);
            if multi.advance().unwrap() == Wait::Now
                && let Some(frame) = multi.frame().unwrap()
            {
                if frame.surfaces.len() == 3 {
                    assert_eq!(frame.surfaces[0].damage, Damage::Rows(&[]));
                    if step == 4 {
                        let has_text = frame.surfaces[1..].iter().any(|s| {
                            s.cells.rows().any(|row| {
                                row.map(|c| c.symbol())
                                    .collect::<String>()
                                    .contains("mid-motion")
                            })
                        });
                        assert!(
                            has_text,
                            "live terminal output must reach the promoted pane surface"
                        );
                        saw_mid_motion_output = true;
                    } else {
                        assert_eq!(frame.surfaces[1].damage, Damage::Rows(&[]));
                        assert_eq!(frame.surfaces[2].damage, Damage::Rows(&[]));
                    }
                    let cursor = frame.cursor.expect("focused pane cursor");
                    assert_ne!(
                        cursor.surface,
                        SurfaceId::FRAME,
                        "focused moving pane cursor must ride on its pane surface"
                    );
                    subcell_origins.push(frame.surfaces[1].origin.x);
                }
                let gen_id = frame.generation;
                drop(frame);
                multi.presented(gen_id, PresentOutcome::Presented);
            }
        }
        assert!(saw_mid_motion_output);
        assert!(
            subcell_origins.iter().any(|&x| x % 10 != 0),
            "moving pane must glide at sub-cell physical pixel origins: {subcell_origins:?}"
        );
        assert!(
            left_resizes.borrow().is_empty() && right_resizes.borrow().is_empty(),
            "pure pane move must never resize PTY"
        );

        // Settle completely (animation_step caps each tick to 50 ms).
        for _ in 0..4 {
            multi.advance_clock(Duration::from_millis(40));
            if multi.advance().unwrap() == Wait::Now {
                let _ = present_next(&mut multi);
            }
        }
        assert_eq!(multi.advance().unwrap(), Wait::Idle);
        assert!(
            left_resizes.borrow().is_empty() && right_resizes.borrow().is_empty(),
            "settled pure move still emits no PTY resize"
        );
    }

    #[test]
    fn resizing_panes_keep_pty_size_until_motion_ends_and_convert_zero_cells() {
        let (app_m, _, left_resizes, right_resizes) = make_panes_app();
        let mut multi = make_host(app_m, 80, 22, 16);
        multi.set_waker(Arc::new(|| {}));
        let _ = drive_to_rest(&mut multi);
        assert_eq!(
            left_resizes.borrow().as_slice(),
            &[TerminalViewport { cols: 38, rows: 19 }]
        );
        assert_eq!(
            right_resizes.borrow().as_slice(),
            &[TerminalViewport { cols: 38, rows: 19 }]
        );
        left_resizes.borrow_mut().clear();
        right_resizes.borrow_mut().clear();

        // Toggle ratio: 40/40 -> 26/54 (left shrinks in place, right moves + grows).
        multi.dispatch(key_event(KeyCode::Char('r')));
        assert_eq!(multi.advance().unwrap(), Wait::Now);
        {
            let frame = multi.frame().unwrap().expect("resize start frame");
            assert_eq!(
                frame.surfaces.len(),
                5,
                "both panes and their right edges promote"
            );
            let gen_id = frame.generation;
            drop(frame);
            multi.presented(gen_id, PresentOutcome::Presented);
        }

        // Throughout the animation, PTY sizes stay untouched and cell damage is 0/frame.
        let mut motion_frames = 0usize;
        for _ in 0..8 {
            multi.advance_clock(Duration::from_millis(24));
            if multi.advance().unwrap() == Wait::Now
                && let Some(frame) = multi.frame().unwrap()
                && frame.surfaces.len() == 5
            {
                motion_frames += 1;
                assert!(
                    frame
                        .surfaces
                        .iter()
                        .all(|surface| surface.damage == Damage::Rows(&[]))
                );
                let left_edge = frame.surfaces[2].clip;
                let right_body = frame.surfaces[3].clip;
                assert_eq!(
                    left_edge.x + i32::try_from(left_edge.width).unwrap(),
                    right_body.x,
                    "adjacent resizing panes must stay flush to the exact pixel"
                );
                assert!(
                    left_resizes.borrow().is_empty() && right_resizes.borrow().is_empty(),
                    "PTY size must be kept until resize motion ends"
                );
                let gen_id = frame.generation;
                drop(frame);
                multi.presented(gen_id, PresentOutcome::Presented);
            }
        }
        assert!(motion_frames >= 5, "expected smooth resize frames");
        assert!(
            multi.surface_motion_draws_for_test() >= 5,
            "expected pane resize motion frames to skip cell repaint via surface-motion fast path"
        );

        // Advance past duration (animation_step caps each tick to 50 ms): motion ends,
        // PTY resizes ONCE to final sizes, surfaces drop to 1.
        for _ in 0..5 {
            multi.advance_clock(Duration::from_millis(40));
            if multi.advance().unwrap() == Wait::Now {
                let _ = present_next(&mut multi);
            }
        }
        assert_eq!(multi.advance().unwrap(), Wait::Idle);
        assert_eq!(
            left_resizes.borrow().as_slice(),
            &[TerminalViewport { cols: 24, rows: 19 }],
            "left PTY must resize exactly once when motion ends"
        );
        assert_eq!(
            right_resizes.borrow().as_slice(),
            &[TerminalViewport { cols: 52, rows: 19 }],
            "right PTY must resize exactly once when motion ends"
        );
    }
}

#[test]
fn surface_motion_falls_back_on_scroll_direction_reversal() {
    let mut multi = make_host(
        ScrollViewsTestApp {
            kind: ScrollWidgetKind::ScrollView,
        },
        50,
        14,
        16,
    );
    let _ = drive_to_rest(&mut multi);
    // Scroll down >1 whole row so scrolling both up and down is in bounds.
    multi.dispatch(pixel_scroll_event(10, 5, 0.0, -25.0));
    let _ = multi.advance().unwrap();
    let clip_y = {
        let frame = multi.frame().unwrap().expect("initial scroll frame");
        assert_eq!(frame.surfaces.len(), 2);
        let clip_y = frame.surfaces[1].clip.y;
        let gen_id = frame.generation;
        drop(frame);
        multi.presented(gen_id, PresentOutcome::Presented);
        clip_y
    };

    // Step further down (same negative overscan direction -> fast path).
    let before = multi.surface_motion_draws_for_test();
    multi.dispatch(pixel_scroll_event(10, 5, 0.0, -4.0));
    let _ = multi.advance().unwrap();
    let _ = present_next(&mut multi);
    assert!(
        multi.surface_motion_draws_for_test() > before,
        "same-direction sub-cell scroll should hit surface-motion fast path"
    );

    // Reverse direction upward (+12 px from -9 px -> +3 px): overscan flips from bottom to top,
    // so the fast path must fall back to repaint the top overscan row.
    let before_rev = multi.surface_motion_draws_for_test();
    multi.dispatch(pixel_scroll_event(10, 5, 0.0, 12.0));
    let _ = multi.advance().unwrap();
    if let Some(frame) = multi.frame().unwrap() {
        assert_eq!(frame.surfaces.len(), 2);
        assert!(
            frame.surfaces[1].origin.y < clip_y,
            "upward scroll must overscan above the clip edge: origin={:?}, clip_y={clip_y}",
            frame.surfaces[1].origin
        );
        let gen_id = frame.generation;
        drop(frame);
        multi.presented(gen_id, PresentOutcome::Presented);
    }
    assert_eq!(
        multi.surface_motion_draws_for_test(),
        before_rev,
        "reversing overscan direction must fall back to repaint the new overscan edge"
    );
}

#[cfg(feature = "terminal")]
mod terminal_pixel_scroll_tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;
    use crate::widgets::{Terminal, TerminalScreen, TerminalScreenHandle};

    struct TerminalScrollApp {
        screen: Rc<RefCell<TerminalScreen>>,
        forwarded: Rc<RefCell<Vec<Vec<u8>>>>,
    }

    #[derive(Clone, Debug)]
    enum TerminalScrollMsg {
        ScrollTo(usize),
    }

    impl Component for TerminalScrollApp {
        type Message = TerminalScrollMsg;
        type State = ();
        type Properties = ();

        fn create_state(&self, _props: &()) {}

        fn update(&mut self, msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            match msg {
                TerminalScrollMsg::ScrollTo(offset) => {
                    self.screen.borrow_mut().set_scrollback(offset);
                    Update::paint()
                }
            }
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            let handle = TerminalScreenHandle::new(Rc::clone(&self.screen));
            let forwarded = Rc::clone(&self.forwarded);
            VStack::new()
                .child(Text::new("Terminal header chrome"))
                .child(
                    Terminal::new()
                        .screen(handle)
                        .border(true)
                        .scrollbar(true)
                        .cursor_blinking(false)
                        .on_scroll_to(ctx.link().callback(TerminalScrollMsg::ScrollTo))
                        .on_mouse_forward(Callback::new(move |bytes: Vec<u8>| {
                            forwarded.borrow_mut().push(bytes);
                        }))
                        .width(Length::Flex(1))
                        .height(Length::Flex(1)),
                )
                .into()
        }
    }

    fn seeded_screen(rows: u16, cols: u16, lines: usize) -> Rc<RefCell<TerminalScreen>> {
        let mut screen = TerminalScreen::new(rows, cols, 200);
        for i in 0..lines {
            let line = format!("term-line-{i:03}: alpha beta gamma delta\r\n");
            screen.process_bytes(line.as_bytes());
        }
        Rc::new(RefCell::new(screen))
    }

    #[test]
    fn terminal_scrollback_pixel_scrolls_with_zero_damage_live_output_and_settles() {
        let screen = seeded_screen(10, 46, 40);
        let forwarded = Rc::new(RefCell::new(Vec::new()));
        let mut multi = make_host(
            TerminalScrollApp {
                screen: Rc::clone(&screen),
                forwarded: Rc::clone(&forwarded),
            },
            50,
            14,
            16,
        );
        multi.set_waker(Arc::new(|| {}));
        let _ = drive_to_rest(&mut multi);
        assert_eq!(multi.advance().unwrap(), Wait::Idle);

        // Step 1: +6 px scrolls up into scrollback (< half of 20 px cell height).
        multi.dispatch(pixel_scroll_event(10, 5, 0.0, 6.0));
        assert_eq!(multi.advance().unwrap(), Wait::Now);
        let (clip_y, scroll_id) = {
            let frame = multi.frame().unwrap().expect("first terminal pixel scroll");
            assert_eq!(frame.surfaces.len(), 2, "terminal content must split");
            let s = &frame.surfaces[1];
            // Scrolling up overscans 1 row above -> origin.y = clip_y - 20 + 6 = clip_y - 14.
            assert_eq!(s.origin.y, s.clip.y - 14);
            let info = (s.clip.y, s.id);
            let gen_id = frame.generation;
            drop(frame);
            multi.presented(gen_id, PresentOutcome::Presented);
            info
        };

        // Step 2: +6 px more -> total +12 px (>= half cell), 0 cell damage, hits fast path.
        let before_fast = multi.surface_motion_draws_for_test();
        multi.dispatch(pixel_scroll_event(10, 5, 0.0, 6.0));
        assert_eq!(multi.advance().unwrap(), Wait::Now);
        {
            let frame = multi
                .frame()
                .unwrap()
                .expect("second terminal pixel scroll");
            assert_eq!(frame.surfaces.len(), 2);
            assert_eq!(frame.surfaces[1].id, scroll_id);
            assert_eq!(frame.surfaces[1].origin.y, clip_y - 8);
            assert_eq!(frame.surfaces[0].damage, Damage::Rows(&[]));
            assert_eq!(frame.surfaces[1].damage, Damage::Rows(&[]));
            let gen_id = frame.generation;
            drop(frame);
            multi.presented(gen_id, PresentOutcome::Presented);
        }
        assert!(
            multi.surface_motion_draws_for_test() > before_fast,
            "sub-row terminal pixel scroll must use zero-repaint surface-motion fast path"
        );

        // Live PTY output arrives while sub-row pixel scrolling is active.
        screen
            .borrow_mut()
            .process_bytes(b"live-output-during-pixel-scroll\r\n");
        let _ = multi.advance().unwrap();
        if let Some(frame) = multi.frame().unwrap() {
            assert_eq!(
                frame.surfaces.len(),
                2,
                "live output must preserve the active terminal scroll surface"
            );
            assert_eq!(frame.surfaces[1].origin.y, clip_y - 8);
            let gen_id = frame.generation;
            drop(frame);
            multi.presented(gen_id, PresentOutcome::Presented);
        }

        // Pause 95 ms to enter settle; ease-out moves origin toward clip_y (1 row up) with 0 cell
        // damage, then settles to 1 surface with scrollback_offset == 1.
        multi.advance_clock(Duration::from_millis(95));
        let _ = multi.advance().unwrap();
        let mut settle_ys = Vec::new();
        for _ in 0..12 {
            multi.advance_clock(Duration::from_millis(20));
            if multi.advance().unwrap() == Wait::Now
                && let Some(frame) = multi.frame().unwrap()
            {
                if frame.surfaces.len() == 2 {
                    assert_eq!(frame.surfaces[0].damage, Damage::Rows(&[]));
                    assert_eq!(frame.surfaces[1].damage, Damage::Rows(&[]));
                    settle_ys.push(frame.surfaces[1].origin.y);
                }
                let gen_id = frame.generation;
                drop(frame);
                multi.presented(gen_id, PresentOutcome::Presented);
            }
        }
        assert!(
            !settle_ys.is_empty() && settle_ys.windows(2).all(|w| w[1] >= w[0]),
            "terminal settle must ease monotonically toward the next row: {settle_ys:?}"
        );
        assert_eq!(multi.advance().unwrap(), Wait::Idle);
        assert_eq!(
            screen.borrow().scrollback_offset(),
            1,
            "settling past half a cell must advance scrollback by 1 row"
        );

        // Enable mouse tracking (1000h): pixel scroll without Shift must forward to child, not split.
        screen.borrow_mut().process_bytes(b"\x1b[?1000h");
        let _ = multi.advance().unwrap();
        let _ = present_next(&mut multi);
        multi.dispatch(pixel_scroll_event(10, 5, 0.0, 24.0));
        let _ = multi.advance().unwrap();
        if let Some(frame) = multi.frame().unwrap() {
            assert_eq!(
                frame.surfaces.len(),
                1,
                "mouse-tracking child must not split a pixel-scroll surface"
            );
            let gen_id = frame.generation;
            drop(frame);
            multi.presented(gen_id, PresentOutcome::Presented);
        }
        assert!(
            !forwarded.borrow().is_empty(),
            "mouse-tracking child must still receive forwarded wheel bytes"
        );
    }
}

#[test]
fn overlay_chrome_is_opt_in_by_widget_or_theme_and_scales_with_cell_width() {
    use std::cell::RefCell;
    use std::rc::Rc;

    use crate::style::{OverlayChrome, OverlayChromePalette, OverlayShadow, Theme};
    use crate::widgets::{Modal, Popover, Toast};

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Mode {
        Default,
        WidgetOptIn,
        ThemeOptIn,
        WidgetOptOutOverTheme,
    }

    struct ChromeApp {
        link: Rc<RefCell<Option<crate::callback::Link<Mode>>>>,
    }

    impl Component for ChromeApp {
        type Message = Mode;
        type Properties = ();
        type State = Mode;

        fn create_state(&self, _: &()) -> Mode {
            Mode::Default
        }

        fn init(&mut self, ctx: &mut Context<Self>) -> Update {
            *self.link.borrow_mut() = Some(ctx.link().clone());
            Update::none()
        }

        fn update(&mut self, msg: Mode, ctx: &mut Context<Self>) -> Update {
            ctx.state = msg;
            if msg == Mode::WidgetOptIn {
                ctx.toast().push(
                    Toast::new("rounded toast")
                        .frame_style(Style::new().bg(Color::Rgb(30, 40, 60)).fg(Color::White))
                        .chrome(OverlayChrome::subtle()),
                );
            }
            Update::full()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            let modal_chrome = match ctx.state {
                Mode::Default | Mode::ThemeOptIn => None,
                Mode::WidgetOptIn => Some(OverlayChrome::soft()),
                Mode::WidgetOptOutOverTheme => Some(OverlayChrome::NONE),
            };
            let popover_chrome = match ctx.state {
                Mode::WidgetOptIn => Some(OverlayChrome::rounded(0.5)),
                _ => None,
            };
            let trigger = Popover::new()
                .open(true)
                .chrome(popover_chrome)
                .trigger(Text::new("trigger"))
                .content(
                    Frame::new()
                        .style(Style::default().bg(Color::Rgb(30, 34, 44)))
                        .child(Text::new("pop")),
                );
            let modal = Modal::new()
                .chrome(modal_chrome)
                .width(Length::Px(24))
                .height(Length::Px(5))
                .frame_style(Style::default().bg(Color::Rgb(24, 28, 38)))
                .child(Text::new("dialog"));
            let body: Element = VStack::new().child(trigger).child(modal).into();
            if matches!(ctx.state, Mode::ThemeOptIn | Mode::WidgetOptOutOverTheme) {
                let theme = Theme {
                    overlay_chrome: OverlayChromePalette::all(
                        OverlayChrome::rounded(1.0).shadow(OverlayShadow::soft()),
                    ),
                    ..Theme::default()
                };
                crate::widgets::ThemeProvider::new(theme).child(body).into()
            } else {
                body
            }
        }
    }

    let mut profile = HostProfile::new(
        80,
        24,
        PixelSize {
            width: 10,
            height: 20,
        },
    );
    profile.max_surfaces = 8;
    profile.clock = ClockMode::Controlled;
    let link_slot = Rc::new(RefCell::new(None));
    let mut host = HostedApp::new(
        App::new(),
        ChromeApp {
            link: Rc::clone(&link_slot),
        },
        (),
        profile,
        crate::host::RecordingHost::default(),
    )
    .expect("hosted app");
    let link = link_slot.borrow().clone().expect("component link");

    let _ = host.advance().unwrap();
    let frame = host.frame().unwrap().expect("initial frame");
    assert!(
        frame.surfaces.len() >= 3,
        "popover and modal should split into surfaces"
    );
    for surface in &frame.surfaces[1..] {
        assert_eq!(surface.corner_radius, 0.0, "default overlay must be square");
        assert!(surface.shadow.is_none(), "default overlay has no shadow");
    }
    let gen_id = frame.generation;
    drop(frame);
    host.presented(gen_id, PresentOutcome::Presented);

    // Widget opt-in (modal soft, popover rounded-only, toast subtle).
    link.send(Mode::WidgetOptIn);
    let _ = host.advance().unwrap();
    host.advance_clock(Duration::from_millis(250));
    let _ = host.advance().unwrap();
    let frame = host.frame().unwrap().expect("widget opt-in frame");
    assert_eq!(frame.surfaces.len(), 4);
    let radii: Vec<f32> = frame.surfaces[1..]
        .iter()
        .map(|s| s.corner_radius)
        .collect();
    assert!(
        radii.contains(&8.5) && radii.contains(&5.0) && radii.contains(&7.0),
        "expected scaled radii 8.5, 5.0, 7.0 in {radii:?}"
    );
    let shadow_count = frame.surfaces[1..]
        .iter()
        .filter(|s| s.shadow.is_some())
        .count();
    assert_eq!(
        shadow_count, 2,
        "modal and toast have shadows, popover does not"
    );
    let gen_id = frame.generation;
    drop(frame);
    host.presented(gen_id, PresentOutcome::Presented);

    // Theme opt-in applies to modal and popover (radius 10.0), while the still-live toast keeps
    // its explicit widget chrome (radius 7.0).
    link.send(Mode::ThemeOptIn);
    let _ = host.advance().unwrap();
    let frame = host.frame().unwrap().expect("theme opt-in frame");
    let themed_count = frame.surfaces[1..]
        .iter()
        .filter(|s| s.corner_radius == 10.0 && s.shadow.is_some_and(|sh| sh.blur == 22.0))
        .count();
    assert_eq!(
        themed_count, 2,
        "modal and popover must inherit theme chrome"
    );
    assert!(
        frame.surfaces[1..].iter().any(|s| s.corner_radius == 7.0),
        "toast must keep its explicit widget chrome over theme"
    );
    let gen_id = frame.generation;
    drop(frame);
    host.presented(gen_id, PresentOutcome::Presented);

    // Explicit widget NONE overrides theme opt-in.
    link.send(Mode::WidgetOptOutOverTheme);
    let _ = host.advance().unwrap();
    let frame = host.frame().unwrap().expect("opt-out frame");
    let modal_surface = frame
        .surfaces
        .iter()
        .skip(1)
        .find(|s| s.corner_radius == 0.0)
        .expect("modal should opt out of theme chrome");
    assert!(modal_surface.shadow.is_none());
}

#[test]
fn explicit_surface_offset_size_opacity_and_chrome_promote_on_multi_surface_and_noop_on_single() {
    use crate::style::{OverlayChrome, OverlayShadow};
    use crate::widgets::Canvas;

    struct ExplicitSurfaceApp;

    impl Component for ExplicitSurfaceApp {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _: &()) {}

        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, _: &Context<Self>) -> Element {
            let lifted = Animated::new(
                Frame::new()
                    .title("Lifted")
                    .border(true)
                    .style(Style::default().bg(Color::Rgb(28, 32, 44)))
                    .child(Text::new("pane")),
            )
            .promote_surface(true)
            .surface_offset(0.5, -0.25)
            .surface_size_delta(-0.4, 0.0)
            .opacity(0.9)
            .surface_chrome(Some(
                OverlayChrome::rounded(0.75).shadow(OverlayShadow::soft()),
            ))
            .key("lifted-pane");

            Canvas::new()
                .child_at(
                    Rect {
                        x: 2,
                        y: 2,
                        w: 16,
                        h: 6,
                    },
                    lifted,
                )
                .into()
        }
    }

    // Single-surface host ignores explicit promotion.
    let mut single = make_host(ExplicitSurfaceApp, 40, 16, 1);
    let _ = single.advance().unwrap();
    let single_frame = single.frame().unwrap().expect("single frame");
    assert_eq!(single_frame.surfaces.len(), 1);
    drop(single_frame);

    // Multi-surface host promotes with sub-cell origin, visual size edge, opacity, and shadow.
    let mut multi = make_host(ExplicitSurfaceApp, 40, 16, 8);
    let _ = multi.advance().unwrap();
    let frame = multi.frame().unwrap().expect("multi frame");
    assert!(
        frame.surfaces.len() >= 2,
        "expected promoted surface (and right border strip), got {}",
        frame.surfaces.len()
    );
    let body = &frame.surfaces[1];
    assert_eq!(
        body.origin.x,
        2 * CELL.width as i32 + (0.5 * CELL.width as f32).round() as i32
    );
    assert_eq!(
        body.origin.y,
        2 * CELL.height as i32 - (0.25 * CELL.height as f32).round() as i32
    );
    assert!((body.opacity - 0.9).abs() < 1e-4);
    assert_eq!(body.corner_radius, 0.75 * CELL.width as f32);
    assert!(body.shadow.is_some());
}

#[test]
fn mouse_region_drag_carries_sub_cell_deltas_and_outside_window_flag() {
    use std::cell::RefCell;
    use std::rc::Rc;

    use crate::core::event::{MouseButton, MouseDragEvent};
    use crate::host::{HostEvent, HostPointer, HostPointerKind};
    use crate::widgets::MouseRegion;

    let log: Rc<RefCell<Vec<(f32, f32, bool)>>> = Rc::new(RefCell::new(Vec::new()));

    struct DragApp {
        log: Rc<RefCell<Vec<(f32, f32, bool)>>>,
    }

    impl Component for DragApp {
        type Message = MouseDragEvent;
        type Properties = ();
        type State = ();

        fn create_state(&self, _: &()) {}

        fn update(&mut self, ev: MouseDragEvent, _: &mut Context<Self>) -> Update {
            self.log
                .borrow_mut()
                .push((ev.exact_delta_x(), ev.exact_delta_y(), ev.outside));
            Update::none()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            MouseRegion::new()
                .drag_threshold(1, 1)
                .on_drag(ctx.link().callback(|ev| ev))
                .on_drag_end(ctx.link().callback(|ev| ev))
                .child(
                    Text::new("drag me")
                        .width(Length::Flex(1))
                        .height(Length::Flex(1)),
                )
                .into()
        }
    }

    let mut host = make_host(
        DragApp {
            log: Rc::clone(&log),
        },
        20,
        10,
        4,
    );
    let _ = host.advance().unwrap();

    let ptr = |kind, col, row, sub, outside| {
        let mut p = HostPointer::new(kind, col, row);
        p.sub_cell = Some(sub);
        p.outside = outside;
        HostEvent::Pointer(p)
    };

    host.dispatch(ptr(
        HostPointerKind::Down(MouseButton::Left),
        5,
        5,
        (2, 4),
        false,
    ));
    let _ = host.advance().unwrap();
    // Cross 1-cell threshold to start drag: x moves from 5 + 2/8 = 5.25 to 6 + 6/8 = 6.75 (+1.5 cells).
    host.dispatch(ptr(
        HostPointerKind::Drag(MouseButton::Left),
        6,
        5,
        (6, 4),
        false,
    ));
    let _ = host.advance().unwrap();
    // Sub-cell move within cell 6: x moves from 6.75 to 6.875 (+0.125 cells) while still inside.
    host.dispatch(ptr(
        HostPointerKind::Drag(MouseButton::Left),
        6,
        5,
        (7, 4),
        false,
    ));
    let _ = host.advance().unwrap();
    // Drag outside window and release outside.
    host.dispatch(ptr(
        HostPointerKind::Drag(MouseButton::Left),
        19,
        5,
        (7, 4),
        true,
    ));
    let _ = host.advance().unwrap();
    host.dispatch(ptr(
        HostPointerKind::Up(MouseButton::Left),
        19,
        5,
        (7, 4),
        true,
    ));
    let _ = host.advance().unwrap();

    let entries = log.borrow();
    assert_eq!(
        entries.len(),
        4,
        "expected 3 drag ticks + 1 end: {entries:?}"
    );
    let expected_first = 1.0 + 4.0 / CELL.width as f32;
    let expected_second = 1.0 / CELL.width as f32;
    assert!(
        (entries[0].0 - expected_first).abs() < 1e-4 && !entries[0].2,
        "got {:?}",
        entries[0]
    );
    assert!(
        (entries[1].0 - expected_second).abs() < 1e-4 && !entries[1].2,
        "got {:?}",
        entries[1]
    );
    assert!(entries[2].2, "drag outside should report outside=true");
    assert!(entries[3].2, "release outside should report outside=true");
}

#[test]
fn unhandled_horizontal_pixel_scroll_delivers_exact_delta_to_root_component() {
    use std::cell::RefCell;
    use std::rc::Rc;

    use crate::core::event::UnhandledScrollEvent;
    use crate::host::{HostEvent, HostScroll, ScrollDelta};

    let received: Rc<RefCell<Vec<UnhandledScrollEvent>>> = Rc::new(RefCell::new(Vec::new()));

    struct ScrollApp {
        received: Rc<RefCell<Vec<UnhandledScrollEvent>>>,
    }

    impl Component for ScrollApp {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _: &()) {}

        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn on_unhandled_scroll(
            &mut self,
            event: UnhandledScrollEvent,
            _: &mut Context<Self>,
        ) -> Update {
            self.received.borrow_mut().push(event);
            Update::none()
        }

        fn view(&self, _: &Context<Self>) -> Element {
            Text::new("canvas").into()
        }
    }

    let mut host = make_host(
        ScrollApp {
            received: Rc::clone(&received),
        },
        20,
        10,
        4,
    );
    let _ = host.advance().unwrap();

    host.dispatch(HostEvent::Scroll(HostScroll::new(
        ScrollDelta::Pixels { x: -4.0, y: 0.0 },
        5,
        5,
    )));
    let _ = host.advance().unwrap();

    let events = received.borrow();
    assert_eq!(events.len(), 1);
    assert!(events[0].by_pixels);
    let expected_dx = -4.0 / CELL.width as f32;
    assert!((events[0].delta_x - expected_dx).abs() < 1e-4);
    assert_eq!(events[0].delta_y, 0.0);
}

/// A horizontal swipe that nothing scrolls reaches the app even when it also moves the pointer onto
/// something that highlights: a repaint for hover is not the swipe being taken.
#[test]
fn a_swipe_that_only_changes_hover_still_reaches_the_app() {
    use std::cell::RefCell;
    use std::rc::Rc;

    use crate::core::event::UnhandledScrollEvent;
    use crate::host::{HostEvent, HostScroll, ScrollDelta};
    use crate::widgets::MouseRegion;

    let received: Rc<RefCell<Vec<UnhandledScrollEvent>>> = Rc::new(RefCell::new(Vec::new()));

    struct HoverApp {
        received: Rc<RefCell<Vec<UnhandledScrollEvent>>>,
    }

    impl Component for HoverApp {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _: &()) {}

        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn on_unhandled_scroll(
            &mut self,
            event: UnhandledScrollEvent,
            _: &mut Context<Self>,
        ) -> Update {
            self.received.borrow_mut().push(event);
            Update::none()
        }

        fn view(&self, _: &Context<Self>) -> Element {
            MouseRegion::new()
                .hover_style(Style::default().bg(Color::Rgb(40, 40, 60)))
                .child(Frame::new().child(Text::new("hover me")))
                .into()
        }
    }

    let mut host = make_host(
        HoverApp {
            received: Rc::clone(&received),
        },
        20,
        10,
        4,
    );
    let _ = host.advance().unwrap();

    host.dispatch(HostEvent::Scroll(HostScroll::new(
        ScrollDelta::Pixels { x: -40.0, y: 0.0 },
        5,
        5,
    )));
    let _ = host.advance().unwrap();

    let events = received.borrow();
    assert_eq!(events.len(), 1, "the app hears the swipe");
    assert!(events[0].delta_x < 0.0);
}

#[test]
fn cursor_trail_keeps_overlays_split_and_composites_active_trail_on_top() {
    use crate::app::CursorTrail;
    use crate::style::{ColorTransform, OverlayChrome};
    use crate::widgets::{Input, Modal};

    struct TrailModalApp;

    #[derive(Default)]
    struct TrailModalState {
        open: bool,
    }

    impl Component for TrailModalApp {
        type Message = ();
        type Properties = ();
        type State = TrailModalState;

        fn create_state(&self, _: &()) -> TrailModalState {
            TrailModalState::default()
        }

        fn init(&mut self, ctx: &mut Context<Self>) -> Update {
            ctx.request_focus("base-input");
            Update::none()
        }

        fn update(&mut self, _: (), ctx: &mut Context<Self>) -> Update {
            ctx.state.open = !ctx.state.open;
            if ctx.state.open {
                ctx.request_focus("modal-input");
            } else {
                ctx.request_focus("base-input");
            }
            Update::full()
        }

        fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
            if key.code == KeyCode::F(2) {
                ctx.link().send(());
                KeyUpdate::handled(Update::none())
            } else {
                KeyUpdate::unhandled(Update::none())
            }
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            let mut root = ZStack::new().child(
                VStack::new()
                    .child(Input::new("").placeholder("base").key("base-input"))
                    .child(Spacer::new()),
            );
            if ctx.state.open {
                root = root.child(
                    Modal::new()
                        .width(Length::Px(24))
                        .height(Length::Px(7))
                        .frame_style(Style::new().bg(Color::Rgb(30, 34, 44)))
                        .backdrop_style(Style::new().transform_bg(ColorTransform::dim(0.35)))
                        .chrome(OverlayChrome::soft())
                        .child(Input::new("").placeholder("modal").key("modal-input")),
                );
            }
            root.into()
        }
    }

    let mut profile = HostProfile::new(40, 16, CELL);
    profile.max_surfaces = 8;
    profile.clock = ClockMode::Controlled;
    let mut host = HostedApp::new(
        App::new().cursor_trail(CursorTrail::new()),
        TrailModalApp,
        (),
        profile,
        (),
    )
    .expect("mount");

    let _ = host.advance().unwrap();
    if let Some(frame) = host.frame().unwrap() {
        let gen_id = frame.generation;
        drop(frame);
        host.presented(gen_id, PresentOutcome::Presented);
    }

    // Open the modal: caret jumps from base-input at top-left to modal-input in the center,
    // starting an active cursor trail. The modal must still split with its chrome and backdrop,
    // and the active trail must composite on a topmost transparent surface above it.
    host.dispatch(HostEvent::Key(KeyEvent::new(KeyCode::F(2), KeyMods::NONE)));
    let _ = host.advance().unwrap();
    if let Some(frame) = host.frame().unwrap() {
        let gen_id = frame.generation;
        drop(frame);
        host.presented(gen_id, PresentOutcome::Presented);
    }
    host.advance_clock(Duration::from_millis(20));
    let _ = host.advance().unwrap();
    let frame = host.frame().unwrap().expect("modal + trail frame");
    assert_eq!(
        frame.surfaces.len(),
        3,
        "modal + active cursor trail must split into 3 surfaces (base, modal, transparent trail)"
    );
    let modal = &frame.surfaces[1];
    assert!(modal.shadow.is_some());
    assert!(modal.corner_radius > 0.0);
    assert!(modal.backdrop.is_some());
    let trail = &frame.surfaces[2];
    assert!(
        trail.cells.cell(39, 15).unwrap().is_transparent(),
        "untouched corner of cursor-trail surface must stay transparent"
    );
    let gen_id = frame.generation;
    drop(frame);
    host.presented(gen_id, PresentOutcome::Presented);

    // Once the trail settles, the trail surface disappears while the modal stays split.
    let mut last_settled = None;
    for _ in 0..30 {
        host.advance_clock(Duration::from_millis(40));
        let _ = host.advance().unwrap();
        if let Some(frame) = host.frame().unwrap() {
            last_settled = Some((
                frame.surfaces.len(),
                frame.surfaces.get(1).is_some_and(|s| s.shadow.is_some()),
                frame.surfaces.get(1).map_or(0.0, |s| s.corner_radius),
            ));
            let gen_id = frame.generation;
            drop(frame);
            host.presented(gen_id, PresentOutcome::Presented);
        }
    }
    let (surface_count, has_shadow, corner_radius) =
        last_settled.expect("trail settle must present a final frame");
    assert_eq!(
        surface_count, 2,
        "settled modal must stay split on surface 1 with no idle trail surface"
    );
    assert!(has_shadow);
    assert!(corner_radius > 0.0);
}

/// A promoted pane inside another promoted pane, like a floating pane on a sliding workspace,
/// keeps its own surface and chrome; the outer surface leaves it out of its cells.
#[test]
fn promoted_pane_inside_a_promoted_pane_keeps_its_own_surface() {
    use crate::style::{OverlayChrome, OverlayShadow};
    use crate::widgets::Canvas;

    struct NestedApp;

    impl Component for NestedApp {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _: &()) {}

        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, _: &Context<Self>) -> Element {
            let inner = Animated::new(
                Frame::new()
                    .style(Style::default().bg(Color::Rgb(28, 32, 44)))
                    .child(Text::new("inner")),
            )
            .promote_surface(true)
            .surface_chrome(Some(
                OverlayChrome::rounded(0.75).shadow(OverlayShadow::soft()),
            ))
            .key("inner-pane");
            let page = Canvas::new()
                .child_at(
                    Rect {
                        x: 0,
                        y: 0,
                        w: 30,
                        h: 1,
                    },
                    Text::new("page"),
                )
                .child_at(
                    Rect {
                        x: 4,
                        y: 3,
                        w: 12,
                        h: 4,
                    },
                    inner,
                );
            Animated::new(page)
                .promote_surface(true)
                .surface_offset(0.5, 0.0)
                .key("page")
        }
    }

    let mut app = make_host(NestedApp, 40, 12, 8);
    let _ = app.advance().unwrap();
    let frame = app.frame().unwrap().expect("frame");
    let text = |surface: &crate::host::Surface<'_>| -> String {
        surface
            .cells
            .rows()
            .flatten()
            .map(|cell| cell.symbol().to_owned())
            .collect()
    };
    let page = frame
        .surfaces
        .iter()
        .position(|s| text(s).contains("page"))
        .expect("the page has a surface");
    let inner = frame
        .surfaces
        .iter()
        .position(|s| s.shadow.is_some())
        .expect("the inner pane keeps its shadowed surface");
    assert!(
        page > 0 && inner > page,
        "the inner pane sits above the page"
    );
    assert!(text(&frame.surfaces[inner]).contains("inner"));
    assert!(
        !text(&frame.surfaces[page]).contains("inner"),
        "the page leaves the inner pane out of its own cells"
    );
    assert_eq!(
        frame.surfaces[inner].origin.x,
        4 * CELL.width as i32 + (0.5 * CELL.width as f32).round() as i32,
        "the inner pane moves with the page"
    );
}

/// A pane flush with the edge of a page that moves by part of a cell is clipped where the page's
/// edge has moved to, not where it was: it neither loses its last half cell nor shows past the page.
#[test]
fn a_nested_pane_is_clipped_where_its_moving_page_is() {
    use crate::widgets::Canvas;

    struct EdgeApp;

    impl Component for EdgeApp {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _: &()) {}

        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, _: &Context<Self>) -> Element {
            let inner = Animated::new(
                Frame::new()
                    .style(Style::default().bg(Color::Rgb(28, 32, 44)))
                    .child(Text::new("inner")),
            )
            .promote_surface(true)
            .key("inner-pane");
            let page = Canvas::new().child_at(
                Rect {
                    x: 12,
                    y: 2,
                    w: 8,
                    h: 3,
                },
                inner,
            );
            let page = Animated::new(page)
                .promote_surface(true)
                .surface_offset(0.5, 0.0)
                .key("page");
            Canvas::new()
                .child_at(
                    Rect {
                        x: 2,
                        y: 1,
                        w: 20,
                        h: 8,
                    },
                    page,
                )
                .into()
        }
    }

    let mut app = make_host(EdgeApp, 40, 12, 8);
    let _ = app.advance().unwrap();
    let frame = app.frame().unwrap().expect("frame");
    let inner = frame
        .surfaces
        .iter()
        .find(|surface| {
            surface
                .cells
                .rows()
                .flatten()
                .map(|cell| cell.symbol().to_owned())
                .collect::<String>()
                .contains("inner")
        })
        .expect("the inner pane has a surface");
    let cw = CELL.width as f32;
    let right = (22.5 * cw).round() as i32;
    assert_eq!(inner.origin.x, (14.5 * cw).round() as i32);
    assert_eq!(
        inner.clip.x + inner.clip.width as i32,
        right,
        "clipped at the page's moved edge"
    );
}

/// Something a promoted page paints after a promoted pane inside it, over that pane, stays on top:
/// the pane gives up its own surface, which would sit above the page and hide it.
#[test]
fn a_later_element_over_a_nested_promoted_pane_stays_on_top() {
    use crate::widgets::Canvas;

    struct CoveredApp;

    impl Component for CoveredApp {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _: &()) {}

        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, _: &Context<Self>) -> Element {
            let inner = Animated::new(
                Frame::new()
                    .style(Style::default().bg(Color::Rgb(28, 32, 44)))
                    .child(Text::new("inner")),
            )
            .promote_surface(true)
            .key("inner-pane");
            let page = Canvas::new()
                .child_at(
                    Rect {
                        x: 4,
                        y: 3,
                        w: 12,
                        h: 4,
                    },
                    inner,
                )
                .child_at(
                    Rect {
                        x: 6,
                        y: 4,
                        w: 5,
                        h: 1,
                    },
                    Text::new("float"),
                );
            Animated::new(page)
                .promote_surface(true)
                .surface_offset(0.5, 0.0)
                .key("page")
        }
    }

    let mut app = make_host(CoveredApp, 40, 12, 8);
    let _ = app.advance().unwrap();
    let frame = app.frame().unwrap().expect("frame");
    let text = |surface: &crate::host::Surface<'_>| -> String {
        surface
            .cells
            .rows()
            .flatten()
            .map(|cell| cell.symbol().to_owned())
            .collect()
    };
    let float = frame
        .surfaces
        .iter()
        .rposition(|s| text(s).contains("float"))
        .expect("the floating text is drawn");
    assert!(
        frame
            .surfaces
            .iter()
            .skip(float + 1)
            .all(|s| !text(s).contains("inner")),
        "no surface with the inner pane sits above the floating text"
    );
}

/// A caret that jumps into a modal sliding into place trails straight to where the modal comes to
/// rest. Aimed at where the slide carries it frame by frame, the trail would first shoot past to
/// the modal's starting place and then follow it back.
#[test]
fn cursor_trail_aims_at_where_a_sliding_modal_comes_to_rest() {
    use crate::app::CursorTrail;
    use crate::widgets::{Input, Modal};

    struct SlidingModalApp;

    #[derive(Default)]
    struct SlidingModalState {
        open: bool,
    }

    impl Component for SlidingModalApp {
        type Message = ();
        type Properties = ();
        type State = SlidingModalState;

        fn create_state(&self, _: &()) -> SlidingModalState {
            SlidingModalState::default()
        }

        fn init(&mut self, ctx: &mut Context<Self>) -> Update {
            ctx.request_focus("base-input");
            Update::none()
        }

        fn update(&mut self, _: (), ctx: &mut Context<Self>) -> Update {
            ctx.state.open = true;
            ctx.request_focus("modal-input");
            Update::full()
        }

        fn on_key(&mut self, _: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
            ctx.link().send(());
            KeyUpdate::handled(Update::none())
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            let mut root = ZStack::new().child(
                VStack::new()
                    .child(Input::new("").placeholder("base").key("base-input"))
                    .child(Spacer::new()),
            );
            if ctx.state.open {
                let rise = VisibilityAnimation::new()
                    .enter(TransitionConfig {
                        duration: Duration::from_millis(400),
                        easing: Easing::Linear,
                    })
                    .slide(0.0, 1.0);
                root = root.child(
                    Modal::new()
                        .width(Length::Px(24))
                        .height(Length::Px(5))
                        .frame_style(Style::new().bg(Color::Rgb(30, 34, 44)))
                        .animation(rise)
                        .child(Input::new("").placeholder("modal").key("modal-input")),
                );
            }
            root.into()
        }
    }

    let mut profile = HostProfile::new(40, 24, CELL);
    profile.max_surfaces = 8;
    profile.clock = ClockMode::Controlled;
    let mut host = HostedApp::new(
        App::new().cursor_trail(CursorTrail::new()),
        SlidingModalApp,
        (),
        profile,
        (),
    )
    .expect("mount");
    let present = |host: &mut HostedApp<SlidingModalApp>| {
        let mut lowest_trail_row = None;
        let mut caret_row = None;
        if let Some(frame) = host.frame().unwrap() {
            for surface in &frame.surfaces {
                if !surface
                    .cells
                    .rows()
                    .flatten()
                    .any(|cell| cell.is_transparent())
                {
                    continue;
                }
                let top = surface.origin.y / CELL.height as i32;
                for (row, mut line) in surface.cells.rows().enumerate() {
                    if line.any(|cell| !cell.is_transparent()) {
                        lowest_trail_row = Some(top + row as i32);
                    }
                }
            }
            caret_row = frame.cursor.and_then(|cursor| {
                let surface = frame.surfaces.iter().find(|s| s.id == cursor.surface)?;
                Some(surface.origin.y / CELL.height as i32 + i32::from(cursor.row))
            });
            let generation = frame.generation;
            drop(frame);
            host.presented(generation, PresentOutcome::Presented);
        }
        (lowest_trail_row, caret_row)
    };

    let _ = host.advance().unwrap();
    present(&mut host);
    host.dispatch(HostEvent::Key(KeyEvent::new(KeyCode::F(2), KeyMods::NONE)));
    let mut lowest = None;
    let mut settled = None;
    for _ in 0..40 {
        let _ = host.advance().unwrap();
        let (trail, caret) = present(&mut host);
        lowest = lowest.max(trail);
        settled = caret.or(settled);
        host.advance_clock(Duration::from_millis(20));
    }
    let settled = settled.expect("the modal's caret shows once everything settles");
    assert!(lowest.is_some(), "the jump drew a trail");
    // The trail's soft edge may spill into the row under the caret; the modal starts 5 rows lower.
    assert!(
        lowest <= Some(settled + 1),
        "the trail reached row {lowest:?}, below the caret's resting row {settled}"
    );
}

/// A sparse layer moved by a sub-cell offset is promoted to a surface the size of its area. Seen
/// through, what lies beneath shows wherever the layer paints nothing, as it does while the layer
/// is not promoted; otherwise the surface hides all of it behind its own background.
#[test]
fn a_see_through_surface_shows_what_lies_beneath_its_unpainted_cells() {
    #[derive(Debug)]
    struct PaintBackground(i16);
    impl CellEffect for PaintBackground {
        fn apply(&self, cell: &mut EffectCell, ctx: &EffectContext) {
            if (ctx.x, ctx.y) == (self.0, 0) {
                cell.set_bg(crate::TerminalColor::Blue);
            }
        }
    }

    struct SparseLayer {
        see_through: bool,
    }

    impl Component for SparseLayer {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _: &()) {}

        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, _: &Context<Self>) -> Element {
            let panel = Text::new("panel").style(Style::new().bg(Color::Rgb(40, 40, 60)));
            let layer = Canvas::new().child_at(
                Rect {
                    x: 4,
                    y: 2,
                    w: 5,
                    h: 1,
                },
                panel,
            );
            ZStack::new()
                .style(Style::new().bg(Color::Rgb(90, 20, 20)))
                .child(Text::new("under"))
                .child(
                    Animated::new(
                        EffectScope::new()
                            .child(layer)
                            .custom_effect(PaintBackground(1))
                            .effect(
                                VisualEffect::Custom(Arc::new(PaintBackground(2)))
                                    .foreground_only(),
                            ),
                    )
                    .surface_offset(0.0, 0.5)
                    .surface_see_through(self.see_through)
                    .key("layer"),
                )
                .into()
        }
    }

    for see_through in [true, false] {
        let mut host = make_host(SparseLayer { see_through }, 20, 6, 4);
        let _ = host.advance().unwrap();
        let frame = host.frame().unwrap().expect("first frame");
        let layer = frame.surfaces.last().expect("the layer surface");
        assert_ne!(layer.id, SurfaceId::FRAME, "the offset layer is promoted");
        let (panel_x, panel_y) = (4 - layer.origin.x / CELL.width as i32, 2);
        let panel = layer
            .cells
            .cell(panel_x as u16, panel_y)
            .expect("panel cell");
        assert!(!panel.is_transparent(), "the panel itself paints");
        let painted = layer.cells.cell(1, 0).unwrap();
        assert_eq!(painted.bg(), Color::Blue);
        assert!(
            !painted.is_transparent(),
            "the effect painted this background"
        );
        assert_eq!(
            layer.cells.cell(2, 0).unwrap().is_transparent(),
            see_through,
            "a foreground-only effect cannot fill the background"
        );
        assert_eq!(
            layer.cells.cell(0, 0).unwrap().is_transparent(),
            see_through,
            "see_through={see_through}: an unpainted cell"
        );
    }
}

/// A caret that jumps into a panel the app slides up itself, a row per frame, trails straight to
/// where the panel stops when the panel says how far it has left to go.
#[test]
fn cursor_trail_aims_at_where_an_app_moved_panel_comes_to_rest() {
    use crate::app::CursorTrail;
    use crate::widgets::Input;

    const REST_ROW: u16 = 10;
    const TRAVEL: u16 = 6;

    #[derive(Clone, Copy)]
    struct RisingPanelApp {
        declares_rest: bool,
    }

    struct RisingPanelState {
        open: bool,
        left: u16,
    }

    impl Component for RisingPanelApp {
        type Message = KeyCode;
        type Properties = ();
        type State = RisingPanelState;

        fn create_state(&self, _: &()) -> RisingPanelState {
            RisingPanelState {
                open: false,
                left: TRAVEL,
            }
        }

        fn init(&mut self, ctx: &mut Context<Self>) -> Update {
            ctx.request_focus("base-input");
            Update::none()
        }

        fn update(&mut self, code: KeyCode, ctx: &mut Context<Self>) -> Update {
            if code == KeyCode::F(2) {
                ctx.state.open = true;
                ctx.request_focus("panel-input");
            } else {
                ctx.state.left = ctx.state.left.saturating_sub(1);
            }
            Update::full()
        }

        fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
            ctx.link().send(key.code);
            KeyUpdate::handled(Update::none())
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            let mut canvas = Canvas::new().child_at(
                Rect {
                    x: 0,
                    y: 0,
                    w: 20,
                    h: 1,
                },
                Input::new("").placeholder("base").key("base-input"),
            );
            if ctx.state.open {
                let left = ctx.state.left;
                canvas = canvas.child_at(
                    Rect {
                        x: 10,
                        y: (REST_ROW + left) as i16,
                        w: 20,
                        h: 1,
                    },
                    Input::new("").placeholder("panel").key("panel-input"),
                );
                let rest = if self.declares_rest {
                    -(left as i16)
                } else {
                    0
                };
                return Animated::new(canvas)
                    .caret_rest_offset(0, rest)
                    .key("panel-layer");
            }
            Animated::new(canvas).key("panel-layer")
        }
    }

    // The lowest row a cursor trail drew on.
    let lowest_trail_row = |declares_rest| {
        let mut host = make_host_with(
            App::new().cursor_trail(CursorTrail::new()),
            RisingPanelApp { declares_rest },
            40,
            24,
            1,
        );
        let mut lowest = 0;
        let step_frame = |host: &mut HostedApp<RisingPanelApp>, lowest: &mut usize| {
            let _ = host.advance().unwrap();
            if let Some(frame) = host.frame().unwrap() {
                let base = &frame.surfaces[0];
                for (row, cells) in base.cells.rows().enumerate() {
                    // Trail cells are block glyphs, or blanks it tinted.
                    let row_has_trail = cells.into_iter().any(|cell| {
                        !cell.symbol().is_ascii()
                            || cell.symbol() == " " && cell.bg() != Color::Reset
                    });
                    if row_has_trail {
                        *lowest = (*lowest).max(row);
                    }
                }
                let generation = frame.generation;
                drop(frame);
                host.presented(generation, PresentOutcome::Presented);
            }
            host.advance_clock(Duration::from_millis(16));
        };
        step_frame(&mut host, &mut lowest);
        host.dispatch(HostEvent::Key(KeyEvent::new(KeyCode::F(2), KeyMods::NONE)));
        for step in 0..30 {
            if (1..=usize::from(TRAVEL)).contains(&step) {
                host.dispatch(HostEvent::Key(KeyEvent::new(KeyCode::F(3), KeyMods::NONE)));
            }
            step_frame(&mut host, &mut lowest);
        }
        lowest
    };
    let declared = lowest_trail_row(true);
    assert!(declared > 0, "the jump drew a trail");
    assert!(
        declared <= usize::from(REST_ROW) + 1,
        "the trail reached row {declared}, below the panel's resting row {REST_ROW}"
    );
    assert!(
        lowest_trail_row(false) > usize::from(REST_ROW) + 1,
        "without the offset the trail chases the panel, which this test must tell apart"
    );
}

#[test]
fn split_modal_integrated_scrollbars_render_on_modal_border() {
    use crate::SearchEntry;

    #[derive(Clone, Copy, Debug)]
    enum ModalBody {
        SearchPalette,
        Table,
        TextArea,
        DocumentView,
    }

    struct IntegratedModalApp(ModalBody);

    impl Component for IntegratedModalApp {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, _ctx: &Context<Self>) -> Element {
            let v_config = ScrollbarConfig::new()
                .variant(ScrollbarVariant::Integrated)
                .thumb('▐');
            let child: Element = match self.0 {
                ModalBody::SearchPalette => {
                    let entries = (0..25)
                        .map(|i| SearchEntry::item(format!("Action {i:02}"), i))
                        .collect::<Vec<_>>();
                    SearchPalette::new()
                        .entries(entries)
                        .input_border(false)
                        .list_border(false)
                        .list_scrollbar(true)
                        .list_scrollbar_config(v_config)
                        .into()
                }
                ModalBody::Table => {
                    let mut table = Table::new()
                        .border(false)
                        .scrollbar(true)
                        .scrollbar_config(v_config)
                        .header(["Name"]);
                    for i in 0..25 {
                        table = table.row([format!("Table row {i:02}")]);
                    }
                    table.into()
                }
                ModalBody::TextArea => {
                    let text = (0..25)
                        .map(|i| {
                            format!(
                                "Editor line {i:02}: alpha beta gamma delta epsilon zeta eta theta iota"
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    TextArea::new(text)
                        .border(false)
                        .wrap(false)
                        .scrollbar(true)
                        .scrollbar_config(v_config)
                        .h_scrollbar(true)
                        .h_scrollbar_variant(ScrollbarVariant::Integrated)
                        .into()
                }
                ModalBody::DocumentView => {
                    let text = (0..25)
                        .map(|i| {
                            format!(
                                "Document line {i:02}: alpha beta gamma delta epsilon zeta eta theta iota"
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    DocumentView::new(text)
                        .border(false)
                        .wrap(false)
                        .scrollbar(true)
                        .scrollbar_config(v_config)
                        .h_scrollbar(true)
                        .h_scrollbar_variant(ScrollbarVariant::Integrated)
                        .into()
                }
            };

            let modal = Modal::new()
                .title("Picker")
                .width(Length::Px(40))
                .height(Length::Px(10))
                .padding(0)
                .border(true)
                .frame_style(Style::new().bg(Color::Rgb(24, 24, 36)))
                .backdrop_style(Style::new().dim_by(0.35))
                .child(child);

            ZStack::new()
                .child(
                    Frame::new()
                        .style(Style::new().bg(Color::Rgb(12, 12, 18)))
                        .child(Text::new("Workspace behind picker")),
                )
                .child(modal)
                .into()
        }
    }

    for kind in [
        ModalBody::SearchPalette,
        ModalBody::Table,
        ModalBody::TextArea,
        ModalBody::DocumentView,
    ] {
        let mut single = make_host(IntegratedModalApp(kind), 80, 24, 1);
        let single_flat = drive_to_rest(&mut single);

        let mut multi = make_host(IntegratedModalApp(kind), 80, 24, 8);
        let _ = multi.advance().expect("advance");
        let frame = multi.frame().expect("frame").expect("initial frame");
        assert_eq!(
            frame.surfaces.len(),
            2,
            "{kind:?}: modal should split onto its own surface"
        );
        let overlay = &frame.surfaces[1];
        assert!(
            overlay.origin.x > 0,
            "{kind:?}: modal must be centered away from column 0"
        );
        let right_col = usize::from(overlay.cells.width().saturating_sub(1));
        let has_v_thumb = overlay.cells.rows().any(|row| {
            row.into_iter()
                .nth(right_col)
                .is_some_and(|cell| cell.symbol() == "▐")
        });
        assert!(
            has_v_thumb,
            "{kind:?}: integrated vertical scrollbar thumb must render on the modal's right border"
        );
        if matches!(kind, ModalBody::TextArea | ModalBody::DocumentView) {
            let bottom_row = usize::from(overlay.cells.height().saturating_sub(1));
            let has_h_thumb = overlay
                .cells
                .rows()
                .nth(bottom_row)
                .is_some_and(|row| row.into_iter().any(|cell| cell.symbol() == "█"));
            assert!(
                has_h_thumb,
                "{kind:?}: integrated horizontal scrollbar thumb must render on the modal's bottom border"
            );
        }
        let multi_flat = flatten_frame(&frame);
        let generation = frame.generation;
        drop(frame);
        multi.presented(generation, PresentOutcome::Presented);

        assert_eq!(
            multi_flat, single_flat,
            "{kind:?}: split modal surface must match single-surface render cell-for-cell"
        );
    }
}

#[test]
fn split_modal_divider_splitter_and_line_bar_match_single_surface() {
    struct ChromeModalApp;

    impl Component for ChromeModalApp {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, _ctx: &Context<Self>) -> Element {
            let left_doc = DocumentView::new("left 1\nleft 2\nleft 3")
                .border(false)
                .line_bar(|line, _| (line == 1).then_some(Color::Green));
            let right_doc = DocumentView::new("right 1\nright 2\nright 3")
                .border(false)
                .line_bar(|line, _| (line == 0).then_some(Color::Red));
            let split = Splitter::new(Orientation::Vertical)
                .child(left_doc)
                .child(right_doc);

            let body = VStack::new()
                .child(Text::new("Header").height(Length::Px(1)))
                .child(
                    Divider::horizontal()
                        .join_frame(true)
                        .label(Text::new("Diff")),
                )
                .child(split);

            let panel = Frame::new()
                .title("Changes")
                .border(true)
                .padding(0)
                .style(Style::new().bg(Color::Rgb(24, 24, 36)))
                .child(body);

            let modal = Modal::new()
                .width(Length::Px(44))
                .height(Length::Px(10))
                .padding(0)
                .border(false)
                .frame_style(Style::new().bg(Color::Rgb(24, 24, 36)))
                .backdrop_style(Style::new().dim_by(0.35))
                .child(panel);

            ZStack::new()
                .child(Frame::new().style(Style::new().bg(Color::Rgb(12, 12, 18))))
                .child(modal)
                .into()
        }
    }

    let mut single = make_host(ChromeModalApp, 80, 24, 1);
    let single_flat = drive_to_rest(&mut single);

    let mut multi = make_host(ChromeModalApp, 80, 24, 8);
    let _ = multi.advance().expect("advance");
    let frame = multi.frame().expect("frame").expect("initial frame");
    assert_eq!(frame.surfaces.len(), 2, "modal should split onto surface 1");
    let overlay = &frame.surfaces[1];
    let has_left_junction = overlay
        .cells
        .rows()
        .any(|row| row.into_iter().next().is_some_and(|c| c.symbol() == "├"));
    let right_col = usize::from(overlay.cells.width().saturating_sub(1));
    let has_right_junction = overlay.cells.rows().any(|row| {
        row.into_iter()
            .nth(right_col)
            .is_some_and(|c| c.symbol() == "┤")
    });
    assert!(
        has_left_junction && has_right_junction,
        "join_frame divider junctions must render on the split modal's border"
    );
    let multi_flat = flatten_frame(&frame);
    let generation = frame.generation;
    drop(frame);
    multi.presented(generation, PresentOutcome::Presented);

    assert_eq!(
        multi_flat, single_flat,
        "split modal with divider, splitter and line bars must match single-surface render"
    );
}

#[test]
fn promoted_pane_integrated_scrollbar_renders_on_frame_border() {
    use crate::style::OverlayChrome;

    #[derive(Clone, Copy, Debug)]
    enum PaneBody {
        List,
        ScrollView,
    }

    struct FloatingPaneApp(PaneBody);

    impl Component for FloatingPaneApp {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, _ctx: &Context<Self>) -> Element {
            let config = ScrollbarConfig::new()
                .variant(ScrollbarVariant::Integrated)
                .thumb('▐');
            let body: Element = match self.0 {
                PaneBody::List => {
                    let items = (0..25)
                        .map(|i| ListItem::new(format!("Pane item {i:02}")))
                        .collect::<Vec<_>>();
                    List::new()
                        .items(items)
                        .border(false)
                        .scrollbar(true)
                        .scrollbar_config(config)
                        .into()
                }
                PaneBody::ScrollView => {
                    let mut rows = VStack::new();
                    for i in 0..25 {
                        rows = rows.child(Text::new(format!("Scroll row {i:02}")));
                    }
                    ScrollView::new()
                        .border(false)
                        .scrollbar(true)
                        .scrollbar_config(config)
                        .child(rows)
                        .into()
                }
            };
            let pane = Animated::new(
                Frame::new()
                    .border(true)
                    .style(Style::new().bg(Color::Rgb(24, 24, 36)))
                    .child(body),
            )
            .surface_chrome(Some(OverlayChrome::rounded(0.75)))
            .key("floating-pane");

            Canvas::new()
                .style(Style::new().bg(Color::Rgb(12, 12, 18)))
                .child_at(
                    Rect {
                        x: 20,
                        y: 4,
                        w: 40,
                        h: 12,
                    },
                    pane,
                )
                .into()
        }
    }

    for kind in [PaneBody::List, PaneBody::ScrollView] {
        let mut single = make_host(FloatingPaneApp(kind), 80, 24, 1);
        let single_flat = drive_to_rest(&mut single);

        let mut multi = make_host(FloatingPaneApp(kind), 80, 24, 8);
        let _ = multi.advance().expect("advance");
        let frame = multi.frame().expect("frame").expect("initial frame");
        assert_eq!(
            frame.surfaces.len(),
            2,
            "{kind:?}: floating pane should promote to its own surface"
        );
        let pane_surface = &frame.surfaces[1];
        let right_col = usize::from(pane_surface.cells.width().saturating_sub(1));
        let has_v_thumb = pane_surface.cells.rows().any(|row| {
            row.into_iter()
                .nth(right_col)
                .is_some_and(|cell| cell.symbol() == "▐")
        });
        assert!(
            has_v_thumb,
            "{kind:?}: promoted pane's integrated scrollbar thumb must render on its right border"
        );
        let multi_flat = flatten_frame(&frame);
        let generation = frame.generation;
        drop(frame);
        multi.presented(generation, PresentOutcome::Presented);

        assert_eq!(
            multi_flat, single_flat,
            "{kind:?}: promoted pane surface with integrated scrollbar must match single-surface render"
        );
    }
}

#[cfg(all(feature = "native-pane", feature = "terminal"))]
#[test]
fn connected_terminal_keeps_the_child_palette_inside_the_pty_and_restores_its_cells() {
    use crate::host::PaneFrame;
    use crate::widgets::Terminal;

    struct Parent {
        snapshot: crate::host::PaneFrameHandle,
        open: Arc<PaneFrame>,
    }
    impl Component for Parent {
        type Message = char;
        type Properties = ();
        type State = char;

        fn create_state(&self, _: &()) -> char {
            'c'
        }
        fn update(&mut self, msg: char, ctx: &mut Context<Self>) -> Update {
            if msg == 'o' {
                self.snapshot.set(self.open.clone());
                return Update::paint();
            }
            ctx.state = msg;
            Update::render()
        }
        fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
            if let KeyCode::Char(c) = key.code {
                ctx.link().send(c);
                return KeyUpdate::handled(Update::render());
            }
            KeyUpdate::unhandled(Update::none())
        }
        fn view(&self, ctx: &Context<Self>) -> Element {
            ctx.set_native_rendering(ctx.state != 'p');
            let tty = Terminal::new()
                .content("PTY")
                .focusable(false)
                .scrollbar(false)
                .h_scrollbar(false)
                .border(true);
            let tty = match ctx.state {
                'd' => tty,
                _ => tty.pane_frame(self.snapshot.clone()),
            };
            let alert = if ctx.state == 'a' {
                EffectScope::new()
                    .cells_only()
                    .tint_by(Color::Rgb(0, 255, 0), 0.1)
            } else {
                EffectScope::new()
            };
            // Rozi keeps this extra border layer mounted after opening a pane.
            let border = Frame::new()
                .border(ctx.state == 'b')
                .style(Style::new().fg(Color::White))
                .child(Text::new(""));
            ZStack::new()
                .passthrough(true)
                .child(alert.child(tty))
                .child(Animated::new(border))
                .into()
        }
    }

    let mut profile = HostProfile::new(80, 24, CELL);
    profile.clock = ClockMode::Controlled;
    profile.max_surfaces = 16;
    profile.native_rendering = true;
    profile.native_text = true;
    let mut child = HostedApp::new(App::new(), PaletteApp, (), profile, ()).unwrap();
    let mut snapshot = || {
        assert_eq!(child.advance().unwrap(), Wait::Now);
        let frame = child.frame().unwrap().unwrap();
        let data = Arc::new(PaneFrame::capture(&frame).unwrap());
        let generation = frame.generation;
        child.presented(generation, PresentOutcome::Presented);
        child.dispatch(key_event(KeyCode::Char('p')));
        data
    };
    let closed = snapshot();
    let open = snapshot();
    let parent = || Parent {
        snapshot: crate::host::PaneFrameHandle::new(closed.clone()),
        open: open.clone(),
    };
    let mut desktop = make_host(parent(), 82, 26, 16);
    assert_eq!(desktop.advance().unwrap(), Wait::Now);
    let frame = desktop.frame().unwrap().unwrap();
    assert_eq!(frame.surfaces.len(), 2);
    let app = &frame.surfaces[1];
    let id = app.id;
    assert_eq!((app.origin.x, app.origin.y), (10, 20));
    assert_eq!((app.clip.width, app.clip.height), (800, 480));
    let generation = frame.generation;
    desktop.presented(generation, PresentOutcome::Presented);

    // Updating only the nested app still needs a presentation, even with an unchanged PTY.
    desktop.dispatch(key_event(KeyCode::Char('o')));
    assert_eq!(desktop.advance().unwrap(), Wait::Now);
    let frame = desktop.frame().unwrap().unwrap();
    assert_eq!(frame.surfaces.len(), 3);
    assert_eq!(frame.surfaces[1].id, id);
    let modal = &frame.surfaces[2];
    assert!(modal.clip.x >= 10 && modal.clip.y >= 20);
    assert_ne!(modal.id, id);
    let generation = frame.generation;
    desktop.presented(generation, PresentOutcome::Presented);

    // The parent can hide and restore embedded drawing without changing the child's frame.
    for (key, plain) in [('p', true), ('c', false)] {
        desktop.dispatch(key_event(KeyCode::Char(key)));
        desktop.advance().unwrap();
        let frame = desktop.frame().unwrap().unwrap();
        assert_eq!(frame.surfaces[1].id, id);
        assert_eq!(frame.surfaces[1].damage, Damage::Full);
        assert_eq!(frame.surfaces[1].primitives.is_empty(), plain);
        assert_eq!(frame.surfaces[2].primitives.is_empty(), plain);
        let generation = frame.generation;
        desktop.presented(generation, PresentOutcome::Presented);
    }

    // A redraw of the host alone must not trigger re-uploading another app's content.
    desktop.request_redraw();
    assert_eq!(desktop.advance().unwrap(), Wait::Now);
    let frame = desktop.frame().unwrap().unwrap();
    assert_eq!(frame.surfaces[1].damage, Damage::Rows(&[]));
    assert!(!frame.surfaces[1].images_changed);
    let generation = frame.generation;
    desktop.presented(generation, PresentOutcome::Lost);
    let frame = desktop.frame().unwrap().unwrap();
    assert_eq!(frame.surfaces[1].damage, Damage::Full);
    let generation = frame.generation;
    desktop.presented(generation, PresentOutcome::Presented);

    // A job finishing in a pane must not switch a visible dialog back
    // to the terminal or cut off the app's input channel.
    desktop.dispatch(key_event(KeyCode::Char('a')));
    assert_eq!(desktop.advance().unwrap(), Wait::Now);
    let frame = desktop.frame().unwrap().unwrap();
    assert_eq!(frame.surfaces.len(), 3);
    assert_eq!(frame.surfaces[1].id, id);
    assert_eq!(frame.surfaces[1].damage, Damage::Full);
    let generation = frame.generation;
    desktop.presented(generation, PresentOutcome::Presented);

    desktop.dispatch(key_event(KeyCode::Char('b')));
    let bordered = drive_to_rest(&mut desktop);
    assert_eq!(bordered.cells[83].symbol, "P");

    desktop.dispatch(key_event(KeyCode::Char('d')));
    let fallback = drive_to_rest(&mut desktop);
    assert_eq!(fallback.cells[83].symbol, "P");
    assert_eq!(drive_to_rest(&mut make_host(parent(), 82, 26, 1)), fallback);
    let resized = drive_to_rest(&mut make_host(parent(), 72, 26, 16));
    assert_eq!(resized.cells[73].symbol, "P");
}
