//! Animation primitives.

pub mod easing;
pub mod exit_animation;
pub mod exit_queue;
mod handle;
pub(crate) mod registry;
pub mod transition;
mod visibility_animation;

pub use easing::{
    CubicBezier, CubicBezierCoordinate, CubicBezierError, Easing, EasingFn,
    MAX_BACK_OVERSHOOT_PERMILLE, STANDARD_BACK_OVERSHOOT_PERMILLE, ease_in_out_cubic,
    ease_in_out_sine, ease_in_quad, ease_out_back, ease_out_elastic, ease_out_quad, linear,
};
pub use exit_animation::ExitAnimation;
pub use exit_queue::{ExitQueue, ExitTransfer};
pub use handle::AnimationHandle;
pub(crate) use registry::AnimationRegistry;
pub use transition::{Lerp, Transition, TransitionConfig};
pub(crate) use visibility_animation::VisibilityAnimationState;
pub use visibility_animation::{
    VisibilityAnimation, VisibilityAnimationContext, VisibilityAnimationPhase,
};

/// How much motion the framework uses for one app.
///
/// Set with [`App::motion`](crate::App::motion). Components can read
/// [`Context::motion`](crate::Context::motion) for their own timers and media.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MotionPreference {
    /// Use the animation settings requested by the app.
    #[default]
    Full,
    /// Keep brief color and opacity transitions. Snap movement and freeze loops.
    Reduced,
    /// Show state changes immediately, without decorative frames.
    Off,
}

impl MotionPreference {
    pub(crate) fn full(self) -> bool {
        self == Self::Full
    }

    pub(crate) fn fade(self, mut config: TransitionConfig) -> TransitionConfig {
        use std::time::Duration;
        config.duration = match self {
            Self::Full => config.duration,
            Self::Reduced => config.duration.min(Duration::from_millis(100)),
            Self::Off => Duration::ZERO,
        };
        config
    }

    pub(crate) fn scroll(self, requested: crate::ScrollBehavior) -> crate::ScrollBehavior {
        if self.full() {
            requested
        } else {
            crate::ScrollBehavior::Instant
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn ease_out_back_is_available_from_animation_facade() {
        let curve = super::ease_out_back(0.5, super::STANDARD_BACK_OVERSHOOT_PERMILLE);
        assert!(curve > 1.0);
        assert_eq!(super::MAX_BACK_OVERSHOOT_PERMILLE, 500);
    }
}
