//! Shared visibility transitions for overlays and inline content.

use std::fmt;
use std::rc::Rc;
use std::time::Duration;

use super::{Easing, Transition, TransitionConfig};
use crate::style::VisualEffect;

/// Direction of a content visibility transition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum VisibilityAnimationPhase {
    /// Becoming visible, including reversal of an unfinished exit.
    Entering,
    /// Fully visible with no lifecycle transition running.
    Visible,
    /// Becoming hidden while retained for its closing transition.
    Exiting,
}

/// Inputs to a visibility animation's effect factory.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct VisibilityAnimationContext {
    /// Current visibility, clamped to `[0, 1]`, independent of direction.
    pub progress: f32,
    /// Whether the content is entering, visible, or exiting.
    pub phase: VisibilityAnimationPhase,
}

impl VisibilityAnimationContext {
    /// Construct inputs for testing an application's effect factory.
    pub fn new(progress: f32, phase: VisibilityAnimationPhase) -> Self {
        Self {
            progress: progress.clamp(0.0, 1.0),
            phase,
        }
    }
}

/// Entry and exit timing for visible content, with an optional application-defined paint effect.
///
/// Progress describes visibility: `0.0` is hidden and `1.0` is fully visible. Enter runs toward
/// one, exit toward zero. Reopening during exit reverses from the current value without snapping.
/// The framework retains closing content and removes its focus and input handlers.
///
/// Without a custom effect, the content fades. A custom effect replaces the content fade, and
/// receives the current progress each draw. It can return any [`VisualEffect`], including a
/// backdrop-aware [`CellEffect`](crate::style::CellEffect) that reveals the live layer beneath it.
/// Overlay backdrop dim follows visibility independently. Inline hosts may reflow height as well.
///
/// For Modal removal, give the element a stable key under a supported `ZStack`, `Canvas`,
/// `VStack`, or `HStack`. For controlled hosts such as Popover and Animated, keep the host mounted
/// and toggle its visibility property.
#[derive(Clone)]
pub struct VisibilityAnimation {
    pub(crate) enter: TransitionConfig,
    pub(crate) exit: TransitionConfig,
    slide: (f32, f32),
    pub(crate) handoff: bool,
    effect: Option<Rc<dyn Fn(VisibilityAnimationContext) -> VisualEffect>>,
}

impl PartialEq for VisibilityAnimation {
    fn eq(&self, other: &Self) -> bool {
        self.enter.duration == other.enter.duration
            && self.enter.easing == other.enter.easing
            && self.exit.duration == other.exit.duration
            && self.exit.easing == other.exit.easing
            && self.slide == other.slide
            && self.handoff == other.handoff
            && match (&self.effect, &other.effect) {
                (None, None) => true,
                (Some(left), Some(right)) => Rc::ptr_eq(left, right),
                _ => false,
            }
    }
}

impl Default for VisibilityAnimation {
    fn default() -> Self {
        Self {
            enter: TransitionConfig {
                duration: Duration::from_millis(150),
                easing: Easing::EaseOutQuad,
            },
            exit: TransitionConfig {
                duration: Duration::from_millis(100),
                easing: Easing::EaseInQuad,
            },
            slide: (0.0, 0.0),
            handoff: false,
            effect: None,
        }
    }
}

impl fmt::Debug for VisibilityAnimation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VisibilityAnimation")
            .field("enter", &self.enter)
            .field("exit", &self.exit)
            .field("slide", &self.slide)
            .field("handoff", &self.handoff)
            .field("custom_effect", &self.effect.is_some())
            .finish()
    }
}

impl VisibilityAnimation {
    /// Fade in over 150 ms and out over 100 ms.
    pub fn new() -> Self {
        Self::default()
    }

    /// Set the duration and easing used to become visible.
    pub fn enter(mut self, config: TransitionConfig) -> Self {
        self.enter = config;
        self
    }

    /// Set the duration and easing used to disappear.
    pub fn exit(mut self, config: TransitionConfig) -> Self {
        self.exit = config;
        self
    }

    /// Travel in from `dx` of the content's own width and `dy` of its own height away.
    ///
    /// Hidden content rests at that offset and moves to its place as visibility rises, so `(1.0,
    /// 0.0)` enters from one full width to the right and leaves the same way. Negative values move
    /// left and up. The distance follows the enter and exit easing, and the fade or custom effect
    /// still runs alongside it.
    ///
    /// Painting only: hit-testing uses the resting rectangle, and content travelling past the
    /// screen edge is clipped there. Overlay hosts (toasts, modals, and popovers) travel; inline
    /// hosts ignore it.
    pub fn slide(mut self, dx: f32, dy: f32) -> Self {
        self.slide = (finite_or_zero(dx), finite_or_zero(dy));
        self
    }

    /// Replace a departing overlay at once instead of animating both.
    ///
    /// One Modal opening in the update that removes another would otherwise fade in over the
    /// fading remains of the first. With handoff set on both, the arriving Modal starts at the
    /// visibility the departing one had reached and the departing one is dropped, so a settled
    /// Modal is replaced in a single frame and its backdrop holds steady. A Modal still fading out
    /// from an earlier update hands off the same way. Opening or closing a Modal on its own
    /// animates as usual.
    ///
    /// Both Modals must be children of the same `ZStack` or `Canvas`.
    pub fn handoff(mut self) -> Self {
        self.handoff = true;
        self
    }

    /// Replace the content fade with an effect evaluated at the current visibility each draw.
    ///
    /// The effect applies to the complete host content, including its title and border, after
    /// painting its children. A backdrop-reading custom effect sees the live cells beneath the
    /// overlay, after its backdrop dim. The factory runs only while visibility is below one;
    /// at one, content paints normally. Factories run on the UI thread and may capture `Rc` data.
    pub fn effect(
        mut self,
        effect: impl Fn(VisibilityAnimationContext) -> VisualEffect + 'static,
    ) -> Self {
        self.effect = Some(Rc::new(effect));
        self
    }

    pub(crate) fn slides(&self) -> bool {
        self.slide != (0.0, 0.0)
    }

    /// Paint offset, in fractional cells, of content `width` by `height` at visibility `progress`.
    pub(crate) fn slide_offset_fractional(
        &self,
        progress: f32,
        width: u16,
        height: u16,
    ) -> (f32, f32) {
        let hidden = 1.0 - progress.clamp(0.0, 1.0);
        (
            self.slide.0 * f32::from(width) * hidden,
            self.slide.1 * f32::from(height) * hidden,
        )
    }

    /// Paint offset, in cells, of content `width` by `height` at visibility `progress`.
    pub(crate) fn slide_offset_cells(&self, progress: f32, width: u16, height: u16) -> (i16, i16) {
        let (dx, dy) = self.slide_offset_fractional(progress, width, height);
        let cells = |offset: f32| {
            offset
                .round()
                .clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16
        };
        (cells(dx), cells(dy))
    }

    pub(crate) fn paints_effect(&self) -> bool {
        self.effect.is_some()
    }

    /// Whether this recipe's custom effect reads the backdrop beneath the overlay while
    /// animating. Keeping such an overlay merged even once settled avoids flipping `1 <-> 2`
    /// surfaces (and paying full-surface conversions) on settle and close.
    pub(crate) fn uses_backdrop_effect(&self) -> bool {
        let probe = VisibilityAnimationContext::new(0.5, VisibilityAnimationPhase::Entering);
        self.effect
            .as_ref()
            .is_some_and(|effect| effect(probe).uses_backdrop())
    }

    pub(crate) fn effect_at(&self, context: VisibilityAnimationContext) -> Option<VisualEffect> {
        if context.progress >= 1.0 {
            return None;
        }
        self.effect.as_ref().map(|effect| effect(context))
    }
}

fn finite_or_zero(value: f32) -> f32 {
    if value.is_finite() { value } else { 0.0 }
}

/// Node-owned timing survives view rebuilds and freezes the active recipe until it settles.
#[derive(Clone)]
pub(crate) struct VisibilityAnimationState {
    pub recipe: VisibilityAnimation,
    progress: f32,
    transition: Option<Transition<f32>>,
    closing: bool,
}

impl VisibilityAnimationState {
    pub fn new(recipe: VisibilityAnimation) -> Self {
        let mut state = Self {
            recipe,
            progress: 0.0,
            transition: None,
            closing: false,
        };
        state.start(false);
        state
    }

    pub fn reconcile(&mut self, recipe: &VisibilityAnimation) {
        self.set_visible(true, recipe);
    }

    pub fn for_visibility(recipe: VisibilityAnimation, visible: bool) -> Self {
        if visible {
            return Self::new(recipe);
        }
        Self {
            recipe,
            progress: 0.0,
            transition: None,
            closing: true,
        }
    }

    pub fn set_visible(&mut self, visible: bool, recipe: &VisibilityAnimation) {
        let target_closing = !visible;
        let changing_direction = self.closing != target_closing;
        if self.transition.is_none() || changing_direction {
            self.recipe = recipe.clone();
        }
        if changing_direction {
            self.start(target_closing);
        }
    }

    fn start(&mut self, closing: bool) {
        self.closing = closing;
        let config = if closing {
            self.recipe.exit
        } else {
            self.recipe.enter
        };
        let target = if closing { 0.0 } else { 1.0 };
        if config.duration.is_zero() {
            self.progress = target;
            self.transition = None;
        } else {
            self.transition = Some(Transition::new(
                self.progress,
                target,
                config.duration,
                config.easing,
            ));
        }
    }

    /// Continue entering from the visibility a departing overlay handed over.
    pub fn take_over(&mut self, progress: f32) {
        self.progress = progress.clamp(0.0, 1.0);
        if self.progress >= 1.0 {
            self.closing = false;
            self.transition = None;
        } else {
            self.start(false);
        }
    }

    pub fn begin_exit(&mut self) -> Duration {
        self.start(true);
        self.recipe.exit.duration
    }

    pub fn progress(&self) -> f32 {
        self.progress.clamp(0.0, 1.0)
    }
    pub fn context(&self) -> VisibilityAnimationContext {
        let phase = if self.closing {
            VisibilityAnimationPhase::Exiting
        } else if self.is_animating() {
            VisibilityAnimationPhase::Entering
        } else {
            VisibilityAnimationPhase::Visible
        };
        VisibilityAnimationContext::new(self.progress(), phase)
    }

    pub fn is_animating(&self) -> bool {
        self.transition.is_some()
    }
    pub fn is_closing(&self) -> bool {
        self.closing
    }
    pub fn exit_finished(&self) -> bool {
        self.closing && self.transition.is_none()
    }

    pub fn tick(&mut self, delta: Duration) -> bool {
        let Some(transition) = &mut self.transition else {
            return false;
        };
        let finished = transition.tick(delta);
        self.progress = transition.current();
        if finished {
            self.transition = None;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timing(ms: u64) -> TransitionConfig {
        TransitionConfig {
            duration: Duration::from_millis(ms),
            easing: Easing::Linear,
        }
    }

    #[test]
    fn slide_offsets_scale_with_hidden_share_and_own_size() {
        let recipe = VisibilityAnimation::new().slide(1.0, -0.5);
        assert_eq!(recipe.slide_offset_cells(0.0, 20, 4), (20, -2));
        assert_eq!(recipe.slide_offset_cells(0.5, 20, 4), (10, -1));
        assert_eq!(recipe.slide_offset_cells(1.0, 20, 4), (0, 0));
        assert!(recipe.slides());
        let ignored = VisibilityAnimation::new().slide(f32::NAN, f32::INFINITY);
        assert!(!ignored.slides());
        assert_ne!(recipe, VisibilityAnimation::new());
    }

    #[test]
    fn closing_before_entry_finishes_preserves_visibility() {
        let mut state = VisibilityAnimationState::new(
            VisibilityAnimation::new()
                .enter(timing(200))
                .exit(timing(100)),
        );
        state.tick(Duration::from_millis(50));
        assert_eq!(state.progress(), 0.25);
        state.begin_exit();
        assert_eq!(state.context().phase, VisibilityAnimationPhase::Exiting);
        assert_eq!(state.progress(), 0.25);
        state.tick(Duration::from_millis(50));
        assert_eq!(state.progress(), 0.125);
        state.tick(Duration::from_millis(50));
        assert!(state.exit_finished());
        assert_eq!(state.progress(), 0.0);
    }

    #[test]
    fn rebuilt_recipes_cannot_replace_an_active_transition() {
        let mut state =
            VisibilityAnimationState::new(VisibilityAnimation::new().enter(timing(200)));
        state.tick(Duration::from_millis(50));
        let replacement = VisibilityAnimation::new().enter(timing(0)).exit(timing(20));
        state.reconcile(&replacement);
        assert_eq!(state.progress(), 0.25);
        assert!(state.is_animating());
        state.tick(Duration::from_millis(150));
        assert_eq!(state.progress(), 1.0);
        state.reconcile(&replacement);
        assert_eq!(state.begin_exit(), Duration::from_millis(20));
        state.tick(Duration::from_millis(10));
        assert_eq!(state.progress(), 0.5);
    }
}
