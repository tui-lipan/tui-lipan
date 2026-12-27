use std::sync::Arc;

/// Immutable, cheaply cloned peak-amplitude envelope for an audio timeline.
///
/// Each bin holds a normalized peak in `0.0..=1.0`. Construct one from raw
/// peaks or PCM on any host (including wasm), or extract one from a local file
/// with [`Self::extract`] / [`crate::MediaPlayer::waveform`] on native targets.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Waveform {
    peaks: Arc<[f32]>,
}

impl Waveform {
    /// An empty waveform with zero bins.
    pub fn empty() -> Self {
        Self::default()
    }

    /// Build a waveform from normalized peak amplitudes in `0.0..=1.0`.
    /// Non-finite values become `0.0` and out-of-range values are clamped.
    pub fn from_peaks(peaks: impl IntoIterator<Item = f32>) -> Self {
        let peaks: Vec<f32> = peaks
            .into_iter()
            .map(|value| {
                if value.is_finite() {
                    value.clamp(0.0, 1.0)
                } else {
                    0.0
                }
            })
            .collect();
        Self {
            peaks: peaks.into(),
        }
    }

    /// Fold interleaved signed 16-bit PCM samples into `bins` peak amplitudes.
    ///
    /// Returns an empty waveform when `bins == 0`, `channels == 0`, or
    /// `samples` contains no complete frame.
    pub fn from_pcm_i16(samples: &[i16], channels: usize, bins: usize) -> Self {
        if bins == 0 || channels == 0 {
            return Self::empty();
        }
        let frames = samples.len() / channels;
        if frames == 0 {
            return Self::empty();
        }
        let mut peaks = vec![0.0f32; bins];
        if frames >= bins {
            for frame_idx in 0..frames {
                let bin = (frame_idx as u128 * bins as u128 / frames as u128) as usize;
                let base = frame_idx * channels;
                let mut peak = peaks[bin];
                for &sample in &samples[base..base + channels] {
                    peak = peak.max(f32::from(sample.unsigned_abs()) / 32768.0);
                }
                peaks[bin] = peak;
            }
        } else {
            for (bin, slot) in peaks.iter_mut().enumerate() {
                let frame_idx = (bin as u128 * frames as u128 / bins as u128) as usize;
                let base = frame_idx * channels;
                let mut peak = 0.0f32;
                for &sample in &samples[base..base + channels] {
                    peak = peak.max(f32::from(sample.unsigned_abs()) / 32768.0);
                }
                *slot = peak;
            }
        }
        Self {
            peaks: peaks.into(),
        }
    }

    /// Peak amplitude bins in `0.0..=1.0`.
    pub fn peaks(&self) -> &[f32] {
        &self.peaks
    }

    /// Number of peak bins.
    pub fn len(&self) -> usize {
        self.peaks.len()
    }

    /// Whether the waveform contains no bins.
    pub fn is_empty(&self) -> bool {
        self.peaks.is_empty()
    }

    /// Resample the envelope to `bins` buckets for display.
    ///
    /// Downsampling preserves the maximum peak in each bucket so loud
    /// transients stay visible. Upsampling maps each target bucket to its
    /// nearest source bin.
    pub fn resample(&self, bins: usize) -> Vec<f32> {
        if bins == 0 || self.peaks.is_empty() {
            return Vec::new();
        }
        let src_len = self.peaks.len();
        if src_len == bins {
            return self.peaks.to_vec();
        }
        let mut out = Vec::with_capacity(bins);
        if src_len > bins {
            for bucket in 0..bins {
                let start = (bucket as u128 * src_len as u128 / bins as u128) as usize;
                let end = (((bucket + 1) as u128 * src_len as u128 / bins as u128) as usize)
                    .max(start + 1)
                    .min(src_len);
                let peak = self.peaks[start..end]
                    .iter()
                    .copied()
                    .fold(0.0f32, f32::max);
                out.push(peak);
            }
        } else {
            for bucket in 0..bins {
                let idx = (bucket as u128 * src_len as u128 / bins as u128) as usize;
                out.push(self.peaks[idx.min(src_len - 1)]);
            }
        }
        out
    }

    /// Extract a peak waveform from the first audio stream of a local file.
    ///
    /// Returns an empty waveform when the file has no audio stream or `bins == 0`.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn extract(
        path: impl AsRef<std::path::Path>,
        bins: usize,
    ) -> Result<Self, crate::MediaError> {
        Ok(
            crate::native::extract_waveform_file(path.as_ref(), bins, || false)?
                .unwrap_or_default(),
        )
    }

    /// Extract a peak waveform, stopping early and reaping FFmpeg if `cancelled` returns `true`.
    ///
    /// Returns `Ok(None)` when cancelled before completion, or `Ok(Some(waveform))` on
    /// completion (an empty waveform if the file has no audio stream or `bins == 0`).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn extract_cancellable(
        path: impl AsRef<std::path::Path>,
        bins: usize,
        cancelled: impl Fn() -> bool,
    ) -> Result<Option<Self>, crate::MediaError> {
        crate::native::extract_waveform_file(path.as_ref(), bins, cancelled)
    }
}
