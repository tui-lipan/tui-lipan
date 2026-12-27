use std::collections::BTreeMap;

/// Byte length of one Linux `/dev/input/js*` event packet (`struct js_event`).
pub const LINUX_JS_EVENT_SIZE: usize = 8;

/// Identifier for a connected gamepad slot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GamepadId(pub u32);

/// Standard digital gamepad buttons following the W3C Standard Gamepad layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GamepadButton {
    /// Bottom face button (A / Cross). W3C index 0.
    South,
    /// Right face button (B / Circle). W3C index 1.
    East,
    /// Left face button (X / Square). W3C index 2.
    West,
    /// Top face button (Y / Triangle). W3C index 3.
    North,
    /// Left shoulder bumper (LB / L1). W3C index 4.
    LeftBumper,
    /// Right shoulder bumper (RB / R1). W3C index 5.
    RightBumper,
    /// Left analog trigger pressed digitally (LT / L2). W3C index 6.
    LeftTrigger,
    /// Right analog trigger pressed digitally (RT / R2). W3C index 7.
    RightTrigger,
    /// Left center button (Back / Select / View). W3C index 8.
    Select,
    /// Right center button (Start / Menu / Options). W3C index 9.
    Start,
    /// Left stick click (L3). W3C index 10.
    LeftStick,
    /// Right stick click (R3). W3C index 11.
    RightStick,
    /// Directional pad up. W3C index 12.
    DPadUp,
    /// Directional pad down. W3C index 13.
    DPadDown,
    /// Directional pad left. W3C index 14.
    DPadLeft,
    /// Directional pad right. W3C index 15.
    DPadRight,
    /// Center home / guide button. W3C index 16.
    Guide,
}

impl GamepadButton {
    /// All 17 buttons in W3C Standard Gamepad index order (`0..=16`).
    pub const ALL: [Self; 17] = [
        Self::South,
        Self::East,
        Self::West,
        Self::North,
        Self::LeftBumper,
        Self::RightBumper,
        Self::LeftTrigger,
        Self::RightTrigger,
        Self::Select,
        Self::Start,
        Self::LeftStick,
        Self::RightStick,
        Self::DPadUp,
        Self::DPadDown,
        Self::DPadLeft,
        Self::DPadRight,
        Self::Guide,
    ];

    const fn bit(self) -> u32 {
        1u32 << (self as u8)
    }
}

/// Standard analog gamepad axes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GamepadAxis {
    /// Left stick horizontal (`-32767` left, `+32767` right).
    LeftX,
    /// Left stick vertical (`-32767` up, `+32767` down).
    LeftY,
    /// Right stick horizontal (`-32767` left, `+32767` right).
    RightX,
    /// Right stick vertical (`-32767` up, `+32767` down).
    RightY,
    /// Left analog trigger (`0` released, `+32767` fully pressed).
    LeftTrigger,
    /// Right analog trigger (`0` released, `+32767` fully pressed).
    RightTrigger,
}

impl GamepadAxis {
    /// All 6 standard analog axes in canonical order.
    pub const ALL: [Self; 6] = [
        Self::LeftX,
        Self::LeftY,
        Self::RightX,
        Self::RightY,
        Self::LeftTrigger,
        Self::RightTrigger,
    ];

    const fn index(self) -> usize {
        self as usize
    }
}

/// Quantize a normalized `[-1.0, 1.0]` axis reading into a deterministic `i16`.
///
/// Non-finite inputs (`NaN`, infinities) map to `0`.
pub fn axis_from_f32(value: f32) -> i16 {
    if !value.is_finite() {
        return 0;
    }
    (value.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16
}

/// Convert a quantized `i16` axis reading to a normalized `[-1.0, 1.0]` float.
pub fn axis_to_f32(value: i16) -> f32 {
    (f32::from(value) / f32::from(i16::MAX)).clamp(-1.0, 1.0)
}

/// A portable, deterministic gamepad input event.
///
/// Axis values use exact `i16` integers so events implement `Eq` and `Hash`
/// and can be recorded and replayed without floating-point drift.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GamepadEvent {
    /// A gamepad became available.
    Connected {
        /// Slot identifier.
        id: GamepadId,
    },
    /// A gamepad disconnected; consumers should treat held controls as released.
    Disconnected {
        /// Slot identifier.
        id: GamepadId,
    },
    /// A standard button changed state.
    Button {
        /// Slot identifier.
        id: GamepadId,
        /// Standard button.
        button: GamepadButton,
        /// `true` on press, `false` on release.
        pressed: bool,
    },
    /// A standard analog axis reported a new quantized value.
    Axis {
        /// Slot identifier.
        id: GamepadId,
        /// Standard axis.
        axis: GamepadAxis,
        /// Quantized reading in `i16` (`-32767..=32767`, or `i16::MIN` from raw hosts).
        value: i16,
    },
}

impl GamepadEvent {
    /// Identifier of the gamepad that produced this event.
    pub const fn id(&self) -> GamepadId {
        match *self {
            Self::Connected { id }
            | Self::Disconnected { id }
            | Self::Button { id, .. }
            | Self::Axis { id, .. } => id,
        }
    }
}

/// Current button and axis state of one gamepad, updated purely from [`GamepadEvent`]s.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GamepadState {
    connected: bool,
    buttons: u32,
    axes: [i16; 6],
}

impl GamepadState {
    /// Construct a disconnected, neutral state.
    pub const fn new() -> Self {
        Self {
            connected: false,
            buttons: 0,
            axes: [0; 6],
        }
    }

    /// Apply one event. Disconnecting clears every button and axis back to neutral.
    pub fn apply(&mut self, event: GamepadEvent) {
        match event {
            GamepadEvent::Connected { .. } => {
                self.connected = true;
            }
            GamepadEvent::Disconnected { .. } => {
                *self = Self::new();
            }
            GamepadEvent::Button {
                button, pressed, ..
            } => {
                self.connected = true;
                if pressed {
                    self.buttons |= button.bit();
                } else {
                    self.buttons &= !button.bit();
                }
            }
            GamepadEvent::Axis { axis, value, .. } => {
                self.connected = true;
                self.axes[axis.index()] = value;
            }
        }
    }

    /// Whether the gamepad is currently connected.
    pub const fn is_connected(&self) -> bool {
        self.connected
    }

    /// Whether `button` is currently held down.
    pub const fn is_pressed(&self, button: GamepadButton) -> bool {
        (self.buttons & button.bit()) != 0
    }

    /// Latest quantized value of `axis`.
    pub const fn axis(&self, axis: GamepadAxis) -> i16 {
        self.axes[axis.index()]
    }

    /// Latest normalized `[-1.0, 1.0]` value of `axis`.
    pub fn axis_f32(&self, axis: GamepadAxis) -> f32 {
        axis_to_f32(self.axis(axis))
    }
}

/// Explicit mapping from standard [`GamepadEvent`]s to game actions `A`,
/// with configurable deadzone hysteresis for analog axes.
///
/// Button bindings fire on press (`pressed: true`). Axis bindings fire once
/// when crossing `press_threshold` and re-arm only after returning inside
/// `release_threshold`, preventing stick noise from double-triggering cell moves.
#[derive(Clone, Debug)]
pub struct GamepadMap<A> {
    buttons: BTreeMap<GamepadButton, A>,
    axis_negative: BTreeMap<GamepadAxis, A>,
    axis_positive: BTreeMap<GamepadAxis, A>,
    press_threshold: u16,
    release_threshold: u16,
    axis_zone: BTreeMap<(GamepadId, GamepadAxis), i8>,
}

impl<A> Default for GamepadMap<A> {
    fn default() -> Self {
        Self::new()
    }
}

impl<A> GamepadMap<A> {
    /// Create an empty mapping with default stick thresholds (`16_384` press, `10_000` release).
    pub fn new() -> Self {
        Self {
            buttons: BTreeMap::new(),
            axis_negative: BTreeMap::new(),
            axis_positive: BTreeMap::new(),
            press_threshold: 16_384,
            release_threshold: 10_000,
            axis_zone: BTreeMap::new(),
        }
    }

    /// Configure analog axis activation (`press`) and hysteresis re-arm (`release`) thresholds.
    ///
    /// Clamps `press` to at least `1` and `release` to `<= press`. Neutral `0`
    /// always clears an active axis zone even when `release == 0`.
    #[must_use]
    pub fn with_thresholds(mut self, press: u16, release: u16) -> Self {
        let press = press.max(1);
        self.press_threshold = press;
        self.release_threshold = release.min(press);
        self
    }

    /// Bind a digital button press to an action.
    #[must_use]
    pub fn bind_button(mut self, button: GamepadButton, action: A) -> Self {
        self.buttons.insert(button, action);
        self
    }

    /// Bind negative deflection on `axis` (for example left or up) to an action.
    #[must_use]
    pub fn bind_axis_negative(mut self, axis: GamepadAxis, action: A) -> Self {
        self.axis_negative.insert(axis, action);
        self
    }

    /// Bind positive deflection on `axis` (for example right or down) to an action.
    #[must_use]
    pub fn bind_axis_positive(mut self, axis: GamepadAxis, action: A) -> Self {
        self.axis_positive.insert(axis, action);
        self
    }

    /// Bind all four D-pad directions to actions.
    #[must_use]
    pub fn bind_dpad(self, up: A, down: A, left: A, right: A) -> Self {
        self.bind_button(GamepadButton::DPadUp, up)
            .bind_button(GamepadButton::DPadDown, down)
            .bind_button(GamepadButton::DPadLeft, left)
            .bind_button(GamepadButton::DPadRight, right)
    }

    /// Bind the left analog stick's four cardinal directions to actions.
    #[must_use]
    pub fn bind_left_stick(self, up: A, down: A, left: A, right: A) -> Self {
        self.bind_axis_negative(GamepadAxis::LeftY, up)
            .bind_axis_positive(GamepadAxis::LeftY, down)
            .bind_axis_negative(GamepadAxis::LeftX, left)
            .bind_axis_positive(GamepadAxis::LeftX, right)
    }

    /// Clear tracked analog stick hysteresis zones (for example on pause or restart).
    pub fn reset(&mut self) {
        self.axis_zone.clear();
    }

    /// Translate one [`GamepadEvent`] into an optional game action.
    pub fn map_event(&mut self, event: GamepadEvent) -> Option<A>
    where
        A: Clone,
    {
        match event {
            GamepadEvent::Connected { .. } => None,
            GamepadEvent::Disconnected { id } => {
                self.axis_zone.retain(|&(pad, _), _| pad != id);
                None
            }
            GamepadEvent::Button {
                button, pressed, ..
            } => {
                if pressed {
                    self.buttons.get(&button).cloned()
                } else {
                    None
                }
            }
            GamepadEvent::Axis { id, axis, value } => {
                let prev = *self.axis_zone.get(&(id, axis)).unwrap_or(&0);
                let v = i32::from(value);
                let press = i32::from(self.press_threshold);
                let release = i32::from(self.release_threshold);
                let next = if v >= press {
                    1
                } else if v <= -press {
                    -1
                } else if prev == 1 && v > 0 && v >= release {
                    1
                } else if prev == -1 && v < 0 && v <= -release {
                    -1
                } else {
                    0
                };
                if next == 0 {
                    self.axis_zone.remove(&(id, axis));
                } else {
                    self.axis_zone.insert((id, axis), next);
                }
                if next == prev {
                    return None;
                }
                match next {
                    1 => self.axis_positive.get(&axis).cloned(),
                    -1 => self.axis_negative.get(&axis).cloned(),
                    _ => None,
                }
            }
        }
    }
}

/// Snapshot of a W3C Standard Gamepad (for example polled from browser
/// `navigator.getGamepads()` or another snapshot-based host).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StandardGamepadSnapshot {
    buttons: u32,
    axes: [i16; 6],
}

impl StandardGamepadSnapshot {
    /// Build a snapshot from W3C Standard Gamepad arrays (`buttons[0..=16]`, `axes[0..=3]`).
    ///
    /// Missing indices default to released / neutral `0`. Extra indices are ignored.
    pub fn from_w3c(buttons: &[bool], axes: &[f32]) -> Self {
        let mut mask = 0u32;
        for (idx, &btn) in GamepadButton::ALL.iter().enumerate() {
            if buttons.get(idx).copied().unwrap_or(false) {
                mask |= btn.bit();
            }
        }
        let mut axis_vals = [0i16; 6];
        for (slot, &v) in axis_vals.iter_mut().take(4).zip(axes.iter()) {
            *slot = axis_from_f32(v);
        }
        if (mask & GamepadButton::LeftTrigger.bit()) != 0 {
            axis_vals[GamepadAxis::LeftTrigger.index()] = i16::MAX;
        }
        if (mask & GamepadButton::RightTrigger.bit()) != 0 {
            axis_vals[GamepadAxis::RightTrigger.index()] = i16::MAX;
        }
        Self {
            buttons: mask,
            axes: axis_vals,
        }
    }

    /// Override analog trigger values (`0.0..=1.0`, matching W3C `GamepadButton.value` for buttons 6 and 7).
    #[must_use]
    pub fn with_triggers(mut self, left: f32, right: f32) -> Self {
        self.axes[GamepadAxis::LeftTrigger.index()] = axis_from_f32(left.clamp(0.0, 1.0));
        self.axes[GamepadAxis::RightTrigger.index()] = axis_from_f32(right.clamp(0.0, 1.0));
        self
    }

    /// Whether `button` is pressed in this snapshot.
    pub const fn button(&self, button: GamepadButton) -> bool {
        (self.buttons & button.bit()) != 0
    }

    /// Quantized axis value in this snapshot.
    pub const fn axis(&self, axis: GamepadAxis) -> i16 {
        self.axes[axis.index()]
    }
}

/// Deterministic differ turning polled [`StandardGamepadSnapshot`]s (such as
/// Web Gamepad API frames) into standard [`GamepadEvent`] streams.
#[derive(Clone, Debug, Default)]
pub struct GamepadPoller {
    states: BTreeMap<GamepadId, StandardGamepadSnapshot>,
    axis_epsilon: u16,
}

impl GamepadPoller {
    /// Create a poller with exact axis change reporting (`axis_epsilon = 0`).
    pub fn new() -> Self {
        Self::default()
    }

    /// Suppress analog axis jitter smaller than `epsilon` unless returning to `0`.
    #[must_use]
    pub fn axis_epsilon(mut self, epsilon: u16) -> Self {
        self.axis_epsilon = epsilon;
        self
    }

    /// Diff the latest snapshot for `id` against the previous snapshot.
    ///
    /// Pass `None` when slot `id` is disconnected.
    pub fn update(
        &mut self,
        id: GamepadId,
        snapshot: Option<StandardGamepadSnapshot>,
    ) -> Vec<GamepadEvent> {
        let mut events = Vec::new();
        let Some(next) = snapshot else {
            if self.states.remove(&id).is_some() {
                events.push(GamepadEvent::Disconnected { id });
            }
            return events;
        };

        let prev = match self.states.get(&id).copied() {
            Some(prev) => prev,
            None => {
                events.push(GamepadEvent::Connected { id });
                StandardGamepadSnapshot::default()
            }
        };

        let mut stored = prev;
        for btn in GamepadButton::ALL {
            let now = next.button(btn);
            if now != prev.button(btn) {
                events.push(GamepadEvent::Button {
                    id,
                    button: btn,
                    pressed: now,
                });
                if now {
                    stored.buttons |= btn.bit();
                } else {
                    stored.buttons &= !btn.bit();
                }
            }
        }
        for axis in GamepadAxis::ALL {
            let old = prev.axis(axis);
            let now = next.axis(axis);
            let changed = (now == 0 && old != 0) || now.abs_diff(old) > self.axis_epsilon;
            if changed {
                events.push(GamepadEvent::Axis {
                    id,
                    axis,
                    value: now,
                });
                stored.axes[axis.index()] = now;
            }
        }
        self.states.insert(id, stored);
        events
    }
}

/// Target for a raw Linux `/dev/input/js*` axis number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinuxJsAxisTarget {
    /// Map to a standard analog axis, optionally inverting its sign.
    Axis {
        /// Destination axis.
        axis: GamepadAxis,
        /// Invert the signed `i16` value (`saturating_neg`).
        invert: bool,
    },
    /// Map a signed Linux trigger axis (`-32767` released .. `+32767` pressed)
    /// into the standard unipolar `0..=32767` trigger range.
    Trigger {
        /// Destination trigger axis.
        axis: GamepadAxis,
    },
    /// Map a Linux D-pad horizontal hat axis (`< 0` = left, `> 0` = right).
    DPadHorizontal,
    /// Map a Linux D-pad vertical hat axis (`< 0` = up, `> 0` = down).
    DPadVertical,
}

/// Explicit mapping for decoding raw 8-byte Linux `/dev/input/js*` packets
/// (`struct js_event`) into portable [`GamepadEvent`]s.
///
/// Pure and safe (`#![forbid(unsafe_code)]`), so it compiles and tests on all
/// platforms while enabling real Linux controller integration via standard file
/// reads in a host or example.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LinuxJsMapping {
    buttons: BTreeMap<u8, GamepadButton>,
    axes: BTreeMap<u8, LinuxJsAxisTarget>,
}

impl LinuxJsMapping {
    /// Empty mapping with no buttons or axes bound.
    pub fn new() -> Self {
        Self::default()
    }

    /// Standard Linux xpad / modern USB & Bluetooth controller layout:
    /// buttons 0..=10 (`South`, `East`, `West`, `North`, bumpers, `Select`,
    /// `Start`, `Guide`, stick clicks) and axes 0..=7 (left stick, unipolar-remapped
    /// triggers on axes 2 and 5, right stick, and D-pad hat axes 6 and 7).
    pub fn standard() -> Self {
        Self::new()
            .bind_button(0, GamepadButton::South)
            .bind_button(1, GamepadButton::East)
            .bind_button(2, GamepadButton::West)
            .bind_button(3, GamepadButton::North)
            .bind_button(4, GamepadButton::LeftBumper)
            .bind_button(5, GamepadButton::RightBumper)
            .bind_button(6, GamepadButton::Select)
            .bind_button(7, GamepadButton::Start)
            .bind_button(8, GamepadButton::Guide)
            .bind_button(9, GamepadButton::LeftStick)
            .bind_button(10, GamepadButton::RightStick)
            .bind_axis(0, GamepadAxis::LeftX, false)
            .bind_axis(1, GamepadAxis::LeftY, false)
            .bind_trigger(2, GamepadAxis::LeftTrigger)
            .bind_axis(3, GamepadAxis::RightX, false)
            .bind_axis(4, GamepadAxis::RightY, false)
            .bind_trigger(5, GamepadAxis::RightTrigger)
            .bind_dpad_axes(6, 7)
    }

    /// Map Linux joystick button `number` to `button`.
    #[must_use]
    pub fn bind_button(mut self, number: u8, button: GamepadButton) -> Self {
        self.buttons.insert(number, button);
        self
    }

    /// Map Linux joystick axis `number` to an analog [`GamepadAxis`].
    #[must_use]
    pub fn bind_axis(mut self, number: u8, axis: GamepadAxis, invert: bool) -> Self {
        self.axes
            .insert(number, LinuxJsAxisTarget::Axis { axis, invert });
        self
    }

    /// Map a signed Linux joystick trigger axis (`-32767..=+32767`) to a
    /// unipolar `0..=32767` [`GamepadAxis`].
    #[must_use]
    pub fn bind_trigger(mut self, number: u8, axis: GamepadAxis) -> Self {
        self.axes
            .insert(number, LinuxJsAxisTarget::Trigger { axis });
        self
    }

    /// Map two Linux hat axes (`horizontal`, `vertical`) to D-pad buttons.
    #[must_use]
    pub fn bind_dpad_axes(mut self, horizontal: u8, vertical: u8) -> Self {
        self.axes
            .insert(horizontal, LinuxJsAxisTarget::DPadHorizontal);
        self.axes.insert(vertical, LinuxJsAxisTarget::DPadVertical);
        self
    }

    /// Decode one 8-byte Linux `js_event` packet into zero or more [`GamepadEvent`]s.
    ///
    /// When `ignore_init` is `true`, synthetic initial-state packets (`type & 0x80`)
    /// emitted when first opening `/dev/input/js*` are skipped.
    pub fn decode(
        &self,
        id: GamepadId,
        packet: [u8; LINUX_JS_EVENT_SIZE],
        ignore_init: bool,
    ) -> Vec<GamepadEvent> {
        const JS_EVENT_BUTTON: u8 = 0x01;
        const JS_EVENT_AXIS: u8 = 0x02;
        const JS_EVENT_INIT: u8 = 0x80;

        let value = i16::from_le_bytes([packet[4], packet[5]]);
        let raw_type = packet[6];
        let number = packet[7];

        if ignore_init && (raw_type & JS_EVENT_INIT) != 0 {
            return Vec::new();
        }

        match raw_type & !JS_EVENT_INIT {
            JS_EVENT_BUTTON => self
                .buttons
                .get(&number)
                .map(|&button| {
                    vec![GamepadEvent::Button {
                        id,
                        button,
                        pressed: value != 0,
                    }]
                })
                .unwrap_or_default(),
            JS_EVENT_AXIS => match self.axes.get(&number).copied() {
                Some(LinuxJsAxisTarget::Axis { axis, invert }) => {
                    let mapped = if invert {
                        value.saturating_neg()
                    } else {
                        value
                    };
                    vec![GamepadEvent::Axis {
                        id,
                        axis,
                        value: mapped,
                    }]
                }
                Some(LinuxJsAxisTarget::Trigger { axis }) => {
                    let mapped = ((i32::from(value) + i32::from(i16::MAX)) / 2)
                        .clamp(0, i32::from(i16::MAX)) as i16;
                    vec![GamepadEvent::Axis {
                        id,
                        axis,
                        value: mapped,
                    }]
                }
                Some(LinuxJsAxisTarget::DPadHorizontal) => vec![
                    GamepadEvent::Button {
                        id,
                        button: GamepadButton::DPadLeft,
                        pressed: value < 0,
                    },
                    GamepadEvent::Button {
                        id,
                        button: GamepadButton::DPadRight,
                        pressed: value > 0,
                    },
                ],
                Some(LinuxJsAxisTarget::DPadVertical) => vec![
                    GamepadEvent::Button {
                        id,
                        button: GamepadButton::DPadUp,
                        pressed: value < 0,
                    },
                    GamepadEvent::Button {
                        id,
                        button: GamepadButton::DPadDown,
                        pressed: value > 0,
                    },
                ],
                None => Vec::new(),
            },
            _ => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Action {
        Up,
        Down,
        Left,
        Right,
        Pause,
    }

    fn js_packet(value: i16, kind: u8, number: u8) -> [u8; LINUX_JS_EVENT_SIZE] {
        let [lo, hi] = value.to_le_bytes();
        [0, 0, 0, 0, lo, hi, kind, number]
    }

    #[test]
    fn gamepad_map_applies_axis_hysteresis_and_resets_on_disconnect() {
        let mut map = GamepadMap::new()
            .with_thresholds(16_000, 9_000)
            .bind_dpad(Action::Up, Action::Down, Action::Left, Action::Right)
            .bind_left_stick(Action::Up, Action::Down, Action::Left, Action::Right)
            .bind_button(GamepadButton::Start, Action::Pause);
        let pad = GamepadId(0);

        // Below threshold produces nothing.
        assert_eq!(
            map.map_event(GamepadEvent::Axis {
                id: pad,
                axis: GamepadAxis::LeftX,
                value: 15_000,
            }),
            None
        );
        // Crossing press threshold triggers Right once.
        assert_eq!(
            map.map_event(GamepadEvent::Axis {
                id: pad,
                axis: GamepadAxis::LeftX,
                value: 18_000,
            }),
            Some(Action::Right)
        );
        // Wobbling between release (9000) and press (16000) does not retrigger.
        assert_eq!(
            map.map_event(GamepadEvent::Axis {
                id: pad,
                axis: GamepadAxis::LeftX,
                value: 11_000,
            }),
            None
        );
        assert_eq!(
            map.map_event(GamepadEvent::Axis {
                id: pad,
                axis: GamepadAxis::LeftX,
                value: 20_000,
            }),
            None
        );
        // Disconnecting clears hysteresis so re-tilting after reconnect triggers cleanly.
        assert_eq!(map.map_event(GamepadEvent::Disconnected { id: pad }), None);
        assert_eq!(
            map.map_event(GamepadEvent::Axis {
                id: pad,
                axis: GamepadAxis::LeftX,
                value: 18_000,
            }),
            Some(Action::Right)
        );
        // Button release produces no action; press produces Pause.
        assert_eq!(
            map.map_event(GamepadEvent::Button {
                id: pad,
                button: GamepadButton::Start,
                pressed: false,
            }),
            None
        );
        assert_eq!(
            map.map_event(GamepadEvent::Button {
                id: pad,
                button: GamepadButton::Start,
                pressed: true,
            }),
            Some(Action::Pause)
        );
    }

    #[test]
    fn w3c_poller_diffs_connect_buttons_axes_and_disconnect() {
        let mut poller = GamepadPoller::new().axis_epsilon(500);
        let pad = GamepadId(0);

        let mut buttons = [false; 17];
        buttons[0] = true; // South
        let snap1 = StandardGamepadSnapshot::from_w3c(&buttons, &[0.5, 0.0, 0.0, 0.0]);
        let ev1 = poller.update(pad, Some(snap1));
        assert_eq!(
            ev1,
            vec![
                GamepadEvent::Connected { id: pad },
                GamepadEvent::Button {
                    id: pad,
                    button: GamepadButton::South,
                    pressed: true,
                },
                GamepadEvent::Axis {
                    id: pad,
                    axis: GamepadAxis::LeftX,
                    value: axis_from_f32(0.5),
                },
            ]
        );

        // Tiny stick jitter within epsilon is suppressed, while return to exact 0 emits.
        let snap2 = StandardGamepadSnapshot::from_w3c(&buttons, &[0.505, 0.0, 0.0, 0.0]);
        assert!(poller.update(pad, Some(snap2)).is_empty());

        buttons[0] = false;
        let snap3 = StandardGamepadSnapshot::from_w3c(&buttons, &[0.0, 0.0, 0.0, 0.0]);
        assert_eq!(
            poller.update(pad, Some(snap3)),
            vec![
                GamepadEvent::Button {
                    id: pad,
                    button: GamepadButton::South,
                    pressed: false,
                },
                GamepadEvent::Axis {
                    id: pad,
                    axis: GamepadAxis::LeftX,
                    value: 0,
                },
            ]
        );

        assert_eq!(
            poller.update(pad, None),
            vec![GamepadEvent::Disconnected { id: pad }]
        );
        assert!(poller.update(pad, None).is_empty());
    }

    #[test]
    fn linux_js_decoder_maps_buttons_inverted_axes_hats_and_init_flag() {
        let mapping = LinuxJsMapping::standard().bind_axis(1, GamepadAxis::LeftY, true);
        let pad = GamepadId(1);

        // Synthetic init packet ignored when ignore_init = true.
        assert!(mapping.decode(pad, js_packet(1, 0x81, 0), true).is_empty());
        assert_eq!(
            mapping.decode(pad, js_packet(1, 0x01, 7), true),
            vec![GamepadEvent::Button {
                id: pad,
                button: GamepadButton::Start,
                pressed: true,
            }]
        );
        // i16::MIN inverted saturates safely to i16::MAX without overflow.
        assert_eq!(
            mapping.decode(pad, js_packet(i16::MIN, 0x02, 1), true),
            vec![GamepadEvent::Axis {
                id: pad,
                axis: GamepadAxis::LeftY,
                value: i16::MAX,
            }]
        );
        // D-pad horizontal hat axis emits deterministic left/right button states.
        assert_eq!(
            mapping.decode(pad, js_packet(-32_767, 0x02, 6), true),
            vec![
                GamepadEvent::Button {
                    id: pad,
                    button: GamepadButton::DPadLeft,
                    pressed: true,
                },
                GamepadEvent::Button {
                    id: pad,
                    button: GamepadButton::DPadRight,
                    pressed: false,
                },
            ]
        );

        let mut state = GamepadState::new();
        for ev in mapping.decode(pad, js_packet(-32_767, 0x02, 6), true) {
            state.apply(ev);
        }
        assert!(state.is_connected());
        assert!(state.is_pressed(GamepadButton::DPadLeft));
        assert!(!state.is_pressed(GamepadButton::DPadRight));
        state.apply(GamepadEvent::Disconnected { id: pad });
        assert!(!state.is_connected());
        assert!(!state.is_pressed(GamepadButton::DPadLeft));
    }

    #[test]
    fn axis_float_conversion_handles_nan_and_bounds() {
        assert_eq!(axis_from_f32(f32::NAN), 0);
        assert_eq!(axis_from_f32(f32::INFINITY), 0);
        assert_eq!(axis_from_f32(2.0), i16::MAX);
        assert_eq!(axis_from_f32(-2.0), -i16::MAX);
        assert_eq!(axis_to_f32(i16::MIN), -1.0);
        assert_eq!(axis_to_f32(i16::MAX), 1.0);
    }

    #[test]
    fn zero_release_threshold_clears_at_neutral_for_triggers_and_sticks() {
        let mut map = GamepadMap::new()
            .with_thresholds(16_000, 0)
            .bind_axis_positive(GamepadAxis::LeftTrigger, Action::Pause)
            .bind_axis_negative(GamepadAxis::LeftX, Action::Left);
        let pad = GamepadId(0);

        // Unipolar trigger activates, stays latched while > 0, and re-arms at neutral 0.
        assert_eq!(
            map.map_event(GamepadEvent::Axis {
                id: pad,
                axis: GamepadAxis::LeftTrigger,
                value: 20_000,
            }),
            Some(Action::Pause)
        );
        assert_eq!(
            map.map_event(GamepadEvent::Axis {
                id: pad,
                axis: GamepadAxis::LeftTrigger,
                value: 1,
            }),
            None
        );
        assert_eq!(
            map.map_event(GamepadEvent::Axis {
                id: pad,
                axis: GamepadAxis::LeftTrigger,
                value: 0,
            }),
            None
        );
        assert_eq!(
            map.map_event(GamepadEvent::Axis {
                id: pad,
                axis: GamepadAxis::LeftTrigger,
                value: 20_000,
            }),
            Some(Action::Pause)
        );

        // Negative stick deflection also clears at neutral 0.
        assert_eq!(
            map.map_event(GamepadEvent::Axis {
                id: pad,
                axis: GamepadAxis::LeftX,
                value: -20_000,
            }),
            Some(Action::Left)
        );
        assert_eq!(
            map.map_event(GamepadEvent::Axis {
                id: pad,
                axis: GamepadAxis::LeftX,
                value: 0,
            }),
            None
        );
        assert_eq!(
            map.map_event(GamepadEvent::Axis {
                id: pad,
                axis: GamepadAxis::LeftX,
                value: -20_000,
            }),
            Some(Action::Left)
        );
    }

    #[test]
    fn linux_js_standard_triggers_remap_signed_range_to_unipolar() {
        let mapping = LinuxJsMapping::standard();
        let pad = GamepadId(0);

        // Released (-32767 and i16::MIN) -> 0, half pull (0) -> 16383, full pull -> 32767.
        for (raw, expected) in [
            (i16::MIN, 0),
            (-i16::MAX, 0),
            (0, 16_383),
            (i16::MAX, i16::MAX),
        ] {
            assert_eq!(
                mapping.decode(pad, js_packet(raw, 0x02, 2), true),
                vec![GamepadEvent::Axis {
                    id: pad,
                    axis: GamepadAxis::LeftTrigger,
                    value: expected,
                }]
            );
            assert_eq!(
                mapping.decode(pad, js_packet(raw, 0x02, 5), true),
                vec![GamepadEvent::Axis {
                    id: pad,
                    axis: GamepadAxis::RightTrigger,
                    value: expected,
                }]
            );
        }

        // Standard trigger works directly with GamepadMap default thresholds (~50% pull).
        let mut map = GamepadMap::new().bind_axis_positive(GamepadAxis::LeftTrigger, Action::Pause);
        let released = mapping.decode(pad, js_packet(-i16::MAX, 0x02, 2), true)[0];
        let pulled = mapping.decode(pad, js_packet(100, 0x02, 2), true)[0];
        assert_eq!(map.map_event(released), None);
        assert_eq!(map.map_event(pulled), Some(Action::Pause));
        assert_eq!(map.map_event(released), None);
        assert_eq!(map.map_event(pulled), Some(Action::Pause));
    }
}
