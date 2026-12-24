use std::io::{self, Write};

use super::native_terminal::{SurfaceTerminalPolicy, set_mouse_capture_enabled};
use super::terminal::control as modes;

/// Turns pixel reporting (DEC 1016) off and puts the host back on SGR (1006) reports.
///
/// Some hosts, Ghostty among them, keep a single report encoding and drop it to X10 when 1016 is
/// reset, rather than back to the SGR encoding that was on before - while still answering a probe
/// of 1006 as set. X10 cannot name a column or row past 223, so on a wide window the reports beyond
/// it stop arriving and the right of the screen ignores the pointer. Asking for 1006 again straight
/// after is harmless on a host whose encodings are independent.
pub(crate) const PIXEL_MOUSE_OFF: &str = "\x1b[?1016l\x1b[?1006h";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TerminalOp {
    EnableRawMode,
    DisableRawMode,
    EnterAlternateScreen,
    LeaveAlternateScreen,
    EnableMouseCapture,
    DisableMouseCapture,
    EnableBracketedPaste,
    DisableBracketedPaste,
    EnableFocusChange,
    DisableFocusChange,
    DisableAutoWrap,
    EnableAutoWrap,
    ShowCursor,
    HideCursor,
    ClearScreen,
    PushKeyboardEnhancement,
    PushModifierKeyReporting,
    PopKeyboardEnhancement,
    DrainPendingInput,
    EnableThemeNotifications,
    DisableThemeNotifications,
    DisablePixelMouse,
    ResetPointer,
    Flush,
}

impl TerminalOp {
    fn rollback(self) -> Option<Self> {
        match self {
            Self::EnableRawMode => Some(Self::DisableRawMode),
            Self::DisableRawMode => Some(Self::EnableRawMode),
            Self::EnterAlternateScreen => Some(Self::LeaveAlternateScreen),
            Self::LeaveAlternateScreen => Some(Self::EnterAlternateScreen),
            Self::EnableMouseCapture => Some(Self::DisableMouseCapture),
            Self::DisableMouseCapture => Some(Self::EnableMouseCapture),
            Self::EnableBracketedPaste => Some(Self::DisableBracketedPaste),
            Self::DisableBracketedPaste => Some(Self::EnableBracketedPaste),
            Self::EnableFocusChange => Some(Self::DisableFocusChange),
            Self::DisableFocusChange => Some(Self::EnableFocusChange),
            Self::DisableAutoWrap => Some(Self::EnableAutoWrap),
            Self::EnableAutoWrap => Some(Self::DisableAutoWrap),
            Self::ShowCursor => Some(Self::HideCursor),
            Self::HideCursor => Some(Self::ShowCursor),
            Self::PushKeyboardEnhancement => Some(Self::PopKeyboardEnhancement),
            Self::PushModifierKeyReporting => Some(Self::PopKeyboardEnhancement),
            Self::PopKeyboardEnhancement => Some(Self::PushKeyboardEnhancement),
            Self::EnableThemeNotifications => Some(Self::DisableThemeNotifications),
            Self::DisableThemeNotifications => Some(Self::EnableThemeNotifications),
            // Not undone: pixel reports were not necessarily on before, and only the input reader
            // can switch them on at a point its decoder sees. It asks again when it resumes.
            Self::ClearScreen
            | Self::Flush
            | Self::DrainPendingInput
            | Self::DisablePixelMouse
            | Self::ResetPointer => None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct TerminalTransitionPlan {
    ops: Vec<TerminalOp>,
}

impl TerminalTransitionPlan {
    fn new(ops: Vec<TerminalOp>) -> Self {
        Self { ops }
    }

    pub(crate) fn ops(&self) -> &[TerminalOp] {
        &self.ops
    }
}

pub(crate) fn enter_plan(
    policy: SurfaceTerminalPolicy,
    mouse_enabled: bool,
    keyboard_enhancement: bool,
) -> TerminalTransitionPlan {
    // Pixel reporting is turned off whatever the host was left in - by a teardown that failed, or an
    // app this one runs inside - because every run starts out reading reports as cells. Only the
    // input reader turns it on, at a point its decoder can see.
    let mut ops = vec![TerminalOp::EnableRawMode, TerminalOp::DisablePixelMouse];
    if policy.uses_alternate_screen {
        ops.push(TerminalOp::EnterAlternateScreen);
    }
    if mouse_enabled {
        ops.push(TerminalOp::EnableMouseCapture);
    }
    ops.push(TerminalOp::EnableBracketedPaste);
    if policy.disable_auto_wrap {
        ops.push(TerminalOp::DisableAutoWrap);
    }
    ops.push(TerminalOp::EnableFocusChange);
    if policy.clear_on_start {
        ops.push(TerminalOp::ClearScreen);
        ops.push(TerminalOp::Flush);
    }
    if keyboard_enhancement {
        ops.push(TerminalOp::PushKeyboardEnhancement);
    }
    TerminalTransitionPlan::new(ops)
}

/// Enable raw mode and enter the alternate screen before probing on fullscreen surfaces that do not
/// need a primary-screen UTF-8 refusal check.
///
/// Keeping raw mode continuously active across the probe eliminates the cooked-mode gap where late
/// replies could echo onto the primary screen, and keeps APC/DECRQM probe traffic off the user's
/// primary scrollback.
#[cfg(unix)]
pub(crate) fn enter_screen_plan(policy: SurfaceTerminalPolicy) -> TerminalTransitionPlan {
    let mut ops = vec![TerminalOp::EnableRawMode];
    if policy.uses_alternate_screen {
        ops.push(TerminalOp::EnterAlternateScreen);
    }
    TerminalTransitionPlan::new(ops)
}

/// Finish terminal entry after [`enter_screen_plan`] and the startup capability probe.
#[cfg(unix)]
pub(crate) fn enter_modes_plan(
    policy: SurfaceTerminalPolicy,
    mouse_enabled: bool,
    keyboard_enhancement: bool,
) -> TerminalTransitionPlan {
    let mut ops = vec![TerminalOp::DisablePixelMouse];
    if mouse_enabled {
        ops.push(TerminalOp::EnableMouseCapture);
    }
    ops.push(TerminalOp::EnableBracketedPaste);
    if policy.disable_auto_wrap {
        ops.push(TerminalOp::DisableAutoWrap);
    }
    ops.push(TerminalOp::EnableFocusChange);
    if policy.clear_on_start {
        ops.push(TerminalOp::ClearScreen);
        ops.push(TerminalOp::Flush);
    }
    if keyboard_enhancement {
        ops.push(TerminalOp::PushKeyboardEnhancement);
    }
    TerminalTransitionPlan::new(ops)
}

pub(crate) fn execute_exit_plan(
    executor: &mut impl TerminalTransitionExecutor,
    policy: SurfaceTerminalPolicy,
    keyboard_enhancement: bool,
) {
    let mut ops = Vec::new();
    if keyboard_enhancement {
        ops.push(TerminalOp::PopKeyboardEnhancement);
    }
    ops.push(TerminalOp::ResetPointer);
    if policy.disable_auto_wrap {
        ops.push(TerminalOp::EnableAutoWrap);
    }
    if policy.uses_alternate_screen {
        ops.push(TerminalOp::LeaveAlternateScreen);
    }
    ops.push(TerminalOp::DisableBracketedPaste);
    ops.push(TerminalOp::DisablePixelMouse);
    ops.push(TerminalOp::DisableMouseCapture);
    ops.push(TerminalOp::DisableFocusChange);
    // Stop all reports before the final terminal round trip. Otherwise mouse
    // motion can still reach the shell after the drain, with echo back on.
    ops.push(TerminalOp::DrainPendingInput);
    ops.push(TerminalOp::DisableRawMode);
    // A failed write must never prevent restoring the tty settings.
    for op in ops {
        let _ = executor.execute_op(op);
    }
}

/// Hand the terminal to another program until [`resume_plan`].
///
/// `pop_keyboard` pops a keyboard enhancement pushed onto the main screen. The
/// alternate screen keeps its own stack, which leaving it already sets aside.
pub(crate) fn suspend_plan(
    policy: SurfaceTerminalPolicy,
    pop_keyboard: bool,
) -> TerminalTransitionPlan {
    let mut ops = vec![TerminalOp::DisableRawMode, TerminalOp::ResetPointer];
    if pop_keyboard {
        ops.push(TerminalOp::PopKeyboardEnhancement);
    }
    if policy.disable_auto_wrap {
        ops.push(TerminalOp::EnableAutoWrap);
    }
    if policy.uses_alternate_screen {
        ops.push(TerminalOp::LeaveAlternateScreen);
    }
    ops.push(TerminalOp::DisableBracketedPaste);
    ops.push(TerminalOp::DisablePixelMouse);
    ops.push(TerminalOp::DisableMouseCapture);
    ops.push(TerminalOp::DisableFocusChange);
    // The presenter hides the cursor on every frame that draws without one, and
    // `Terminal` only shows it again when it is dropped - which does not happen
    // here, because the app is coming back. Whoever gets the terminal next (a
    // shell prompt, `read`, a pager) would otherwise inherit `?25l` and show no
    // cursor at all.
    ops.push(TerminalOp::ShowCursor);
    ops.push(TerminalOp::Flush);
    TerminalTransitionPlan::new(ops)
}

/// Take the terminal back after [`suspend_plan`]; `push_keyboard` restores the
/// main-screen keyboard enhancement that plan popped.
pub(crate) fn resume_plan(
    policy: SurfaceTerminalPolicy,
    mouse_enabled: bool,
    push_keyboard: bool,
) -> TerminalTransitionPlan {
    let mut ops = vec![TerminalOp::EnableRawMode];
    if policy.uses_alternate_screen {
        ops.push(TerminalOp::EnterAlternateScreen);
    }
    if mouse_enabled {
        ops.push(TerminalOp::EnableMouseCapture);
    }
    ops.push(TerminalOp::EnableBracketedPaste);
    if policy.disable_auto_wrap {
        ops.push(TerminalOp::DisableAutoWrap);
    }
    ops.push(TerminalOp::EnableFocusChange);
    if push_keyboard {
        ops.push(TerminalOp::PushKeyboardEnhancement);
    }
    ops.push(TerminalOp::Flush);
    TerminalTransitionPlan::new(ops)
}

/// Turn SGR-pixels reporting off. Only the input reader turns it on, at a point its decoder sees.
#[cfg(unix)]
pub(crate) fn disable_pixel_mouse_plan() -> TerminalTransitionPlan {
    TerminalTransitionPlan::new(vec![TerminalOp::DisablePixelMouse, TerminalOp::Flush])
}

#[cfg(unix)]
pub(crate) fn theme_notification_plan(enabled: bool) -> TerminalTransitionPlan {
    TerminalTransitionPlan::new(vec![
        if enabled {
            TerminalOp::EnableThemeNotifications
        } else {
            TerminalOp::DisableThemeNotifications
        },
        TerminalOp::Flush,
    ])
}

pub(crate) fn modifier_key_reporting_plan(enabled: bool) -> TerminalTransitionPlan {
    TerminalTransitionPlan::new(vec![
        TerminalOp::PopKeyboardEnhancement,
        if enabled {
            TerminalOp::PushModifierKeyReporting
        } else {
            TerminalOp::PushKeyboardEnhancement
        },
        TerminalOp::Flush,
    ])
}

pub(crate) trait TerminalTransitionExecutor {
    fn execute_op(&mut self, op: TerminalOp) -> io::Result<()>;
}

#[cfg(unix)]
pub(crate) fn execute_plan<E: TerminalTransitionExecutor>(
    executor: &mut E,
    plan: &TerminalTransitionPlan,
) -> io::Result<()> {
    for &op in plan.ops() {
        executor.execute_op(op)?;
    }
    Ok(())
}

pub(crate) fn execute_plan_with_rollback<E: TerminalTransitionExecutor>(
    executor: &mut E,
    plan: &TerminalTransitionPlan,
) -> io::Result<()> {
    let mut applied = Vec::new();
    for &op in plan.ops() {
        if let Err(err) = executor.execute_op(op) {
            rollback_applied(executor, &applied);
            return Err(err);
        }
        applied.push(op);
    }
    Ok(())
}

fn rollback_applied<E: TerminalTransitionExecutor>(executor: &mut E, applied: &[TerminalOp]) {
    for op in applied.iter().rev().filter_map(|op| op.rollback()) {
        let _ = executor.execute_op(op);
    }
}

#[cfg(unix)]
pub(crate) fn rollback_plan<E: TerminalTransitionExecutor>(
    executor: &mut E,
    plan: &TerminalTransitionPlan,
) {
    rollback_applied(executor, plan.ops());
}

pub(crate) struct TransitionWriter<W> {
    writer: W,
}

impl<W> TransitionWriter<W> {
    pub(crate) fn new(writer: W) -> Self {
        Self { writer }
    }

    #[cfg(test)]
    pub(crate) fn into_inner(self) -> W {
        self.writer
    }
}

// Kitty defaults disambiguate escapes (1) and report event types (2). Physical modifier
// tracking adds alternate keys (4), all keys (8) and associated text (16).
const KEYBOARD_FLAGS: u8 = 1 | 2;
const MODIFIER_FLAGS: u8 = KEYBOARD_FLAGS | 4 | 8 | 16;

impl<W: Write> TerminalTransitionExecutor for TransitionWriter<W> {
    fn execute_op(&mut self, op: TerminalOp) -> io::Result<()> {
        let out = &mut self.writer;
        match op {
            TerminalOp::EnableRawMode => return modes::enable_raw_mode(),
            TerminalOp::DisableRawMode => return modes::disable_raw_mode(),
            TerminalOp::DrainPendingInput => {
                crate::style::flush_pending_terminal_responses_on_exit();
                return Ok(());
            }
            TerminalOp::EnterAlternateScreen => modes::queue(out, modes::ENTER)?,
            TerminalOp::LeaveAlternateScreen => {
                // Fullscreen frames may have left their foreground active.
                #[cfg(unix)]
                out.write_all(b"\x1b[0m")?;
                modes::queue(out, modes::LEAVE)?;
            }
            TerminalOp::EnableMouseCapture => return set_mouse_capture_enabled(out, true),
            TerminalOp::DisableMouseCapture => return set_mouse_capture_enabled(out, false),
            TerminalOp::EnableBracketedPaste => modes::queue(out, modes::PASTE_ON)?,
            TerminalOp::DisableBracketedPaste => modes::queue(out, modes::PASTE_OFF)?,
            TerminalOp::EnableFocusChange => modes::queue(out, modes::FOCUS_ON)?,
            TerminalOp::DisableFocusChange => modes::queue(out, modes::FOCUS_OFF)?,
            TerminalOp::DisableAutoWrap => out.write_all(b"\x1b[?7l")?,
            TerminalOp::EnableAutoWrap => out.write_all(b"\x1b[?7h")?,
            TerminalOp::ShowCursor => modes::queue(out, modes::SHOW)?,
            TerminalOp::HideCursor => modes::queue(out, modes::HIDE)?,
            TerminalOp::ClearScreen => out.write_all(b"\x1b[2J\x1b[H")?,
            TerminalOp::PushKeyboardEnhancement => {
                modes::queue(out, modes::push_keyboard(KEYBOARD_FLAGS))?
            }
            TerminalOp::PushModifierKeyReporting => {
                modes::queue(out, modes::push_keyboard(MODIFIER_FLAGS))?
            }
            TerminalOp::PopKeyboardEnhancement => modes::queue(out, modes::POP_KEYBOARD)?,
            // Subscribe, then ask once (CSI ? 996 n) so the current scheme is known before
            // the first change.
            TerminalOp::EnableThemeNotifications => out.write_all(b"\x1b[?2031h\x1b[?996n")?,
            TerminalOp::DisableThemeNotifications => out.write_all(b"\x1b[?2031l")?,
            // Named fallback handles hosts that ignore empty resets. Supporting hosts then restore
            // their configured default, and disabling mouse capture restores text on older hosts.
            TerminalOp::ResetPointer => out.write_all(b"\x1b]22;default\x1b\\\x1b]22;\x1b\\")?,
            TerminalOp::DisablePixelMouse => out.write_all(PIXEL_MOUSE_OFF.as_bytes())?,
            TerminalOp::Flush => {}
        }
        out.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct MockExecutor {
        ops: Vec<TerminalOp>,
        fail_on: Option<TerminalOp>,
    }

    impl TerminalTransitionExecutor for MockExecutor {
        fn execute_op(&mut self, op: TerminalOp) -> io::Result<()> {
            if self.fail_on == Some(op) {
                return Err(io::Error::other("planned failure"));
            }
            self.ops.push(op);
            Ok(())
        }
    }

    fn fullscreen_policy() -> SurfaceTerminalPolicy {
        SurfaceTerminalPolicy {
            uses_alternate_screen: true,
            disable_auto_wrap: false,
            clear_on_start: true,
        }
    }

    /// Asking for every key as an escape code costs the host's decoded text, which is what a layout
    /// composes `Shift`+letter, AltGr, dead keys, and IME commits into. No hover refresh is worth
    /// typing the wrong character.
    #[test]
    fn keyboard_enhancement_leaves_text_keys_to_the_host() {
        use crossterm::event::KeyboardEnhancementFlags as Flags;
        let flags = Flags::from_bits_retain(KEYBOARD_FLAGS);
        assert!(!flags.contains(Flags::REPORT_ALL_KEYS_AS_ESCAPE_CODES));
        assert!(flags.contains(Flags::DISAMBIGUATE_ESCAPE_CODES));
    }

    #[cfg(unix)]
    #[test]
    fn unix_modes_keep_the_console_commands_wire_format() {
        use crossterm::event::*;
        fn bytes(command: impl crossterm::Command) -> String {
            let mut out = String::new();
            command.write_ansi(&mut out).unwrap();
            out
        }
        assert_eq!(
            modes::ENTER,
            bytes(crossterm::terminal::EnterAlternateScreen)
        );
        assert_eq!(
            modes::LEAVE,
            bytes(crossterm::terminal::LeaveAlternateScreen)
        );
        assert_eq!(modes::SHOW, bytes(crossterm::cursor::Show));
        assert_eq!(modes::HIDE, bytes(crossterm::cursor::Hide));
        assert_eq!(modes::MOUSE_ON, bytes(EnableMouseCapture));
        assert_eq!(modes::MOUSE_OFF, bytes(DisableMouseCapture));
        assert_eq!(modes::FOCUS_ON, bytes(EnableFocusChange));
        assert_eq!(modes::FOCUS_OFF, bytes(DisableFocusChange));
        assert_eq!(modes::PASTE_ON, bytes(EnableBracketedPaste));
        assert_eq!(modes::PASTE_OFF, bytes(DisableBracketedPaste));
        assert_eq!(modes::POP_KEYBOARD, bytes(PopKeyboardEnhancementFlags));

        for flags in [KEYBOARD_FLAGS, MODIFIER_FLAGS] {
            assert_eq!(
                modes::push_keyboard(flags),
                bytes(PushKeyboardEnhancementFlags(
                    KeyboardEnhancementFlags::from_bits_retain(flags)
                ))
            );
        }
    }

    #[test]
    fn exit_stops_reports_then_drains_before_restoring_echo_even_on_write_failure() {
        use TerminalOp::*;
        for fail_on in [
            None,
            Some(PopKeyboardEnhancement),
            Some(DisableMouseCapture),
        ] {
            let mut executor = MockExecutor {
                fail_on,
                ..MockExecutor::default()
            };
            execute_exit_plan(&mut executor, fullscreen_policy(), true);
            let [stopped @ .., DrainPendingInput, DisableRawMode] = executor.ops.as_slice() else {
                panic!(
                    "expected drain then echo restoration at exit: {:?}",
                    executor.ops
                );
            };
            for op in [
                PopKeyboardEnhancement,
                DisableMouseCapture,
                DisableFocusChange,
            ] {
                if Some(op) != fail_on {
                    assert!(stopped.contains(&op), "{op:?} must precede the drain");
                }
            }
        }
    }

    #[test]
    fn handoff_resume_plan_does_not_push_keyboard_enhancement() {
        let plan = resume_plan(fullscreen_policy(), true, false);
        assert_eq!(
            plan.ops(),
            &[
                TerminalOp::EnableRawMode,
                TerminalOp::EnterAlternateScreen,
                TerminalOp::EnableMouseCapture,
                TerminalOp::EnableBracketedPaste,
                TerminalOp::EnableFocusChange,
                TerminalOp::Flush,
            ]
        );
    }

    #[test]
    fn handoff_suspend_plan_hands_back_a_visible_cursor() {
        // The presenter leaves `?25l` set while the app draws frames without a cursor
        // and only undoes it when `Terminal` drops, which a handoff never does.
        // Whatever runs next - a shell prompt, a pager - gets the terminal with
        // no visible cursor unless the plan shows it here.
        let plan = suspend_plan(fullscreen_policy(), false);
        #[cfg(unix)]
        {
            let mut writer = TransitionWriter::new(Vec::new());
            writer.execute_op(TerminalOp::LeaveAlternateScreen).unwrap();
            assert_eq!(writer.into_inner(), b"\x1b[0m\x1b[?1049l");
        }
        assert_eq!(
            plan.ops(),
            &[
                TerminalOp::DisableRawMode,
                TerminalOp::ResetPointer,
                TerminalOp::LeaveAlternateScreen,
                TerminalOp::DisableBracketedPaste,
                TerminalOp::DisablePixelMouse,
                TerminalOp::DisableMouseCapture,
                TerminalOp::DisableFocusChange,
                TerminalOp::ShowCursor,
                TerminalOp::Flush,
            ]
        );
    }

    #[test]
    fn an_inline_handoff_pops_the_keyboard_enhancement_and_pushes_it_back() {
        // An inline surface shares the main screen with the shell, so its
        // keyboard enhancement would otherwise outlive the handoff.
        let inline = SurfaceTerminalPolicy {
            uses_alternate_screen: false,
            disable_auto_wrap: false,
            clear_on_start: false,
        };
        let suspend = suspend_plan(inline, true);
        assert_eq!(
            &suspend.ops()[..3],
            &[
                TerminalOp::DisableRawMode,
                TerminalOp::ResetPointer,
                TerminalOp::PopKeyboardEnhancement
            ]
        );
        let resume = resume_plan(inline, true, true);
        assert_eq!(
            resume
                .ops()
                .iter()
                .filter(|op| **op == TerminalOp::PushKeyboardEnhancement)
                .count(),
            1
        );
        assert_eq!(resume.ops().last(), Some(&TerminalOp::Flush));
    }

    #[test]
    fn enter_plan_includes_keyboard_enhancement_when_requested() {
        let plan = enter_plan(fullscreen_policy(), true, true);
        assert_eq!(
            plan.ops().last(),
            Some(&TerminalOp::PushKeyboardEnhancement)
        );
    }

    #[cfg(unix)]
    #[test]
    fn split_fullscreen_enter_plans_cover_every_enter_op_and_roll_back_cleanly() {
        let policy = fullscreen_policy();
        let pre = enter_screen_plan(policy);
        let post = enter_modes_plan(policy, true, true);
        assert_eq!(
            pre.ops(),
            &[TerminalOp::EnableRawMode, TerminalOp::EnterAlternateScreen]
        );
        assert_eq!(
            post.ops(),
            &[
                TerminalOp::DisablePixelMouse,
                TerminalOp::EnableMouseCapture,
                TerminalOp::EnableBracketedPaste,
                TerminalOp::EnableFocusChange,
                TerminalOp::ClearScreen,
                TerminalOp::Flush,
                TerminalOp::PushKeyboardEnhancement,
            ]
        );

        let mut executor = MockExecutor {
            fail_on: Some(TerminalOp::PushKeyboardEnhancement),
            ..MockExecutor::default()
        };
        execute_plan_with_rollback(&mut executor, &pre).unwrap();
        let err = execute_plan_with_rollback(&mut executor, &post).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::Other);
        rollback_plan(&mut executor, &pre);
        assert_eq!(
            executor.ops,
            vec![
                TerminalOp::EnableRawMode,
                TerminalOp::EnterAlternateScreen,
                TerminalOp::DisablePixelMouse,
                TerminalOp::EnableMouseCapture,
                TerminalOp::EnableBracketedPaste,
                TerminalOp::EnableFocusChange,
                TerminalOp::ClearScreen,
                TerminalOp::Flush,
                TerminalOp::DisableFocusChange,
                TerminalOp::DisableBracketedPaste,
                TerminalOp::DisableMouseCapture,
                TerminalOp::LeaveAlternateScreen,
                TerminalOp::DisableRawMode,
            ]
        );
    }

    #[test]
    fn pointer_reset_includes_a_named_default_for_hosts_without_empty_reset() {
        let mut executor = TransitionWriter::new(Vec::new());
        executor.execute_op(TerminalOp::ResetPointer).unwrap();
        assert_eq!(
            executor.into_inner(),
            b"\x1b]22;default\x1b\\\x1b]22;\x1b\\"
        );
    }

    #[test]
    fn enter_failure_rolls_back_applied_terminal_modes() {
        let plan = enter_plan(fullscreen_policy(), true, true);
        let mut executor = MockExecutor {
            fail_on: Some(TerminalOp::PushKeyboardEnhancement),
            ..MockExecutor::default()
        };

        let err = execute_plan_with_rollback(&mut executor, &plan).unwrap_err();

        assert_eq!(err.kind(), io::ErrorKind::Other);
        assert_eq!(
            executor.ops,
            vec![
                TerminalOp::EnableRawMode,
                TerminalOp::DisablePixelMouse,
                TerminalOp::EnterAlternateScreen,
                TerminalOp::EnableMouseCapture,
                TerminalOp::EnableBracketedPaste,
                TerminalOp::EnableFocusChange,
                TerminalOp::ClearScreen,
                TerminalOp::Flush,
                TerminalOp::DisableFocusChange,
                TerminalOp::DisableBracketedPaste,
                TerminalOp::DisableMouseCapture,
                TerminalOp::LeaveAlternateScreen,
                TerminalOp::DisableRawMode,
            ]
        );
    }

    #[test]
    fn resume_failure_rolls_back_without_keyboard_enhancement() {
        let plan = resume_plan(fullscreen_policy(), true, false);
        let mut executor = MockExecutor {
            fail_on: Some(TerminalOp::EnableFocusChange),
            ..MockExecutor::default()
        };

        let err = execute_plan_with_rollback(&mut executor, &plan).unwrap_err();

        assert_eq!(err.kind(), io::ErrorKind::Other);
        assert_eq!(
            executor.ops,
            vec![
                TerminalOp::EnableRawMode,
                TerminalOp::EnterAlternateScreen,
                TerminalOp::EnableMouseCapture,
                TerminalOp::EnableBracketedPaste,
                TerminalOp::DisableBracketedPaste,
                TerminalOp::DisableMouseCapture,
                TerminalOp::LeaveAlternateScreen,
                TerminalOp::DisableRawMode,
            ]
        );
    }

    #[test]
    #[cfg(unix)]
    fn theme_notification_operations_emit_exact_dec_mode_2031_sequences() {
        let mut executor = TransitionWriter::new(Vec::new());

        assert_eq!(
            theme_notification_plan(false).ops(),
            &[TerminalOp::DisableThemeNotifications, TerminalOp::Flush]
        );
        execute_plan(&mut executor, &theme_notification_plan(true)).unwrap();
        execute_plan(&mut executor, &theme_notification_plan(false)).unwrap();

        assert_eq!(executor.into_inner(), b"\x1b[?2031h\x1b[?996n\x1b[?2031l");
    }

    #[test]
    #[cfg(unix)]
    fn theme_notification_enable_rolls_back_on_later_enter_failure() {
        let mut plan = theme_notification_plan(true);
        plan.ops.push(TerminalOp::Flush);
        let mut executor = MockExecutor {
            fail_on: Some(TerminalOp::Flush),
            ..MockExecutor::default()
        };

        execute_plan_with_rollback(&mut executor, &plan).unwrap_err();

        assert!(executor.ops.windows(2).any(|ops| {
            ops == [
                TerminalOp::EnableThemeNotifications,
                TerminalOp::DisableThemeNotifications,
            ]
        }));
    }

    #[test]
    fn modifier_reporting_replaces_and_restores_the_baseline_keyboard_mode() {
        assert_eq!(
            modifier_key_reporting_plan(true).ops(),
            &[
                TerminalOp::PopKeyboardEnhancement,
                TerminalOp::PushModifierKeyReporting,
                TerminalOp::Flush,
            ]
        );
        assert_eq!(
            modifier_key_reporting_plan(false).ops(),
            &[
                TerminalOp::PopKeyboardEnhancement,
                TerminalOp::PushKeyboardEnhancement,
                TerminalOp::Flush,
            ]
        );
    }
}
