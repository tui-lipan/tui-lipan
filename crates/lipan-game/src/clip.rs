use std::time::Duration;

use crate::Sprite;

/// How a [`SpriteClip`] behaves once elapsed time reaches its total duration.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Playback {
    /// Wrap back to the first frame and repeat indefinitely.
    #[default]
    Loop,
    /// Stop and hold the final frame once the clip finishes.
    Once,
}

#[derive(Clone, Debug)]
struct ClipFrame {
    sprite: Sprite,
    end_nanos: u128,
}

/// A reusable, deterministic sequence of timed [`Sprite`] frames.
///
/// Owns no wall clock or mutable playhead, so many entities can share one clip
/// at different elapsed times or phase offsets. Pass an elapsed [`Duration`]
/// from your simulation (such as fixed-step ticks) to sample or draw a frame.
#[derive(Clone, Debug)]
pub struct SpriteClip {
    frames: Vec<ClipFrame>,
    total: Duration,
    playback: Playback,
}

impl SpriteClip {
    /// Build a clip from frames with individual durations.
    ///
    /// Returns `None` if `frames` is empty, any frame duration is zero, or the
    /// combined duration overflows [`Duration`].
    ///
    /// ```
    /// use std::time::Duration;
    /// use lipan_game::{Playback, Sprite, SpriteClip};
    ///
    /// let a = Sprite::from_rows(&["A"], |ch| Some(ch.into())).unwrap();
    /// let b = Sprite::from_rows(&["B"], |ch| Some(ch.into())).unwrap();
    /// let clip = SpriteClip::new(
    ///     [(a, Duration::from_millis(100)), (b, Duration::from_millis(300))],
    ///     Playback::Loop,
    /// )
    /// .unwrap();
    ///
    /// assert_eq!(clip.frame_index(Duration::from_millis(99)), 0);
    /// assert_eq!(clip.frame_index(Duration::from_millis(100)), 1);
    /// assert_eq!(clip.frame_index(Duration::from_millis(400)), 0);
    /// ```
    pub fn new(
        frames: impl IntoIterator<Item = (Sprite, Duration)>,
        playback: Playback,
    ) -> Option<Self> {
        let mut built = Vec::new();
        let mut total = Duration::ZERO;
        for (sprite, duration) in frames {
            if duration.is_zero() {
                return None;
            }
            total = total.checked_add(duration)?;
            built.push(ClipFrame {
                sprite,
                end_nanos: total.as_nanos(),
            });
        }
        if built.is_empty() {
            return None;
        }
        Some(Self {
            frames: built,
            total,
            playback,
        })
    }

    /// Build a clip where every frame shares the same duration.
    ///
    /// Returns `None` if `frames` is empty, `frame_duration` is zero, or the
    /// combined duration overflows [`Duration`].
    pub fn uniform(
        frames: impl IntoIterator<Item = Sprite>,
        frame_duration: Duration,
        playback: Playback,
    ) -> Option<Self> {
        Self::new(
            frames.into_iter().map(|sprite| (sprite, frame_duration)),
            playback,
        )
    }

    /// Playback mode chosen when the clip was built.
    pub fn playback(&self) -> Playback {
        self.playback
    }

    /// Number of frames in the clip. Always at least one.
    pub fn frame_count(&self) -> usize {
        self.frames.len()
    }

    /// Total duration of one full pass through the clip.
    pub fn duration(&self) -> Duration {
        self.total
    }

    /// Whether a [`Playback::Once`] clip has reached or passed its end.
    /// Always `false` for [`Playback::Loop`].
    pub fn is_finished(&self, elapsed: Duration) -> bool {
        self.playback == Playback::Once && elapsed >= self.total
    }

    fn seek_nanos(&self, elapsed: Duration) -> Option<u128> {
        match self.playback {
            Playback::Loop => Some(elapsed.as_nanos() % self.total.as_nanos()),
            Playback::Once => (elapsed < self.total).then_some(elapsed.as_nanos()),
        }
    }

    fn index_at_nanos(&self, pos: u128) -> usize {
        self.frames.partition_point(|frame| frame.end_nanos <= pos)
    }

    /// Zero-based index of the frame active at `elapsed`.
    pub fn frame_index(&self, elapsed: Duration) -> usize {
        match self.seek_nanos(elapsed) {
            Some(pos) => self.index_at_nanos(pos),
            None => self.frames.len() - 1,
        }
    }

    /// Sprite active at `elapsed`.
    pub fn frame(&self, elapsed: Duration) -> &Sprite {
        &self.frames[self.frame_index(elapsed)].sprite
    }

    /// Time left from `elapsed` until the next frame boundary, or until a
    /// [`Playback::Once`] clip finishes on its final frame.
    ///
    /// Returns `None` once a one-shot clip has finished, or for a single-frame
    /// looping clip whose active frame never changes.
    pub fn until_next(&self, elapsed: Duration) -> Option<Duration> {
        if self.playback == Playback::Loop && self.frames.len() == 1 {
            return None;
        }
        let pos = self.seek_nanos(elapsed)?;
        let remaining = self.frames[self.index_at_nanos(pos)].end_nanos - pos;
        Some(Duration::new(
            (remaining / 1_000_000_000) as u64,
            (remaining % 1_000_000_000) as u32,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn glyph(ch: char) -> Sprite {
        let text = ch.to_string();
        Sprite::from_rows(&[text.as_str()], |c| Some(c.into())).unwrap()
    }

    #[test]
    fn variable_duration_loop_wraps_and_seeks_deterministically() {
        let clip = SpriteClip::new(
            [
                (glyph('A'), Duration::from_millis(100)),
                (glyph('B'), Duration::from_millis(250)),
                (glyph('C'), Duration::from_millis(50)),
            ],
            Playback::Loop,
        )
        .unwrap();

        assert_eq!(clip.playback(), Playback::Loop);
        assert_eq!(clip.frame_count(), 3);
        assert_eq!(clip.duration(), Duration::from_millis(400));

        for (ms, expected_index, expected_until) in [
            (0, 0, 100),
            (99, 0, 1),
            (100, 1, 250),
            (349, 1, 1),
            (350, 2, 50),
            (399, 2, 1),
            (400, 0, 100),
            (900, 1, 250),
            // Seeking backwards returns the exact earlier frame.
            (50, 0, 50),
        ] {
            let elapsed = Duration::from_millis(ms);
            assert_eq!(clip.frame_index(elapsed), expected_index, "at {ms}ms");
            assert!(!clip.is_finished(elapsed), "at {ms}ms");
            assert_eq!(
                clip.until_next(elapsed),
                Some(Duration::from_millis(expected_until)),
                "at {ms}ms"
            );
        }
    }

    #[test]
    fn one_shot_holds_final_frame_and_reports_completion() {
        let clip = SpriteClip::uniform(
            [glyph('1'), glyph('2'), glyph('3')],
            Duration::from_millis(120),
            Playback::Once,
        )
        .unwrap();

        assert_eq!(clip.playback(), Playback::Once);
        assert_eq!(clip.duration(), Duration::from_millis(360));
        assert_eq!(clip.frame_index(Duration::ZERO), 0);
        assert_eq!(clip.frame_index(Duration::from_millis(120)), 1);
        assert_eq!(clip.frame_index(Duration::from_millis(240)), 2);
        assert!(!clip.is_finished(Duration::from_millis(359)));
        assert_eq!(
            clip.until_next(Duration::from_millis(359)),
            Some(Duration::from_millis(1))
        );
        assert!(clip.is_finished(Duration::from_millis(360)));
        assert_eq!(clip.frame_index(Duration::from_millis(360)), 2);
        assert_eq!(clip.until_next(Duration::from_millis(360)), None);
        assert!(clip.is_finished(Duration::MAX));
        assert_eq!(clip.frame_index(Duration::MAX), 2);
        assert_eq!(clip.until_next(Duration::MAX), None);
    }

    #[test]
    fn rejects_empty_zero_duration_and_overflowing_clips() {
        assert!(SpriteClip::new([], Playback::Loop).is_none());
        assert!(SpriteClip::uniform([], Duration::from_millis(50), Playback::Once).is_none());
        assert!(
            SpriteClip::new(
                [
                    (glyph('A'), Duration::from_millis(50)),
                    (glyph('B'), Duration::ZERO),
                ],
                Playback::Loop,
            )
            .is_none()
        );
        assert!(SpriteClip::uniform([glyph('A')], Duration::ZERO, Playback::Loop).is_none());
        assert!(
            SpriteClip::new(
                [
                    (glyph('A'), Duration::MAX),
                    (glyph('B'), Duration::from_nanos(1)),
                ],
                Playback::Once,
            )
            .is_none()
        );
    }

    #[test]
    fn handles_single_frame_clips_and_extreme_durations_without_overflow() {
        let still = SpriteClip::new([(glyph('S'), Duration::MAX)], Playback::Loop).unwrap();
        assert_eq!(still.frame_index(Duration::MAX), 0);
        assert!(!still.is_finished(Duration::MAX));
        assert_eq!(still.until_next(Duration::ZERO), None);

        let oneshot = SpriteClip::new([(glyph('S'), Duration::MAX)], Playback::Once).unwrap();
        let almost = Duration::MAX - Duration::from_nanos(1);
        assert!(!oneshot.is_finished(almost));
        assert_eq!(oneshot.until_next(almost), Some(Duration::from_nanos(1)));
        assert!(oneshot.is_finished(Duration::MAX));
        assert_eq!(oneshot.until_next(Duration::MAX), None);

        let half = Duration::MAX / 2;
        let long_loop =
            SpriteClip::new([(glyph('A'), half), (glyph('B'), half)], Playback::Loop).unwrap();
        // Duration::MAX is odd in nanoseconds (u64::MAX * 1e9 + 999_999_999),
        // so 2 * (Duration::MAX / 2) = Duration::MAX - 1ns.
        assert_eq!(long_loop.frame_index(Duration::MAX), 0);
        assert_eq!(
            long_loop.until_next(Duration::MAX),
            Some(half - Duration::from_nanos(1))
        );
    }
}
