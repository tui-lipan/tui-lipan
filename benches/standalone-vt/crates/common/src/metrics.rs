//! Memory accounting (`/proc/self/smaps_rollup` and `/proc/self/status`) and
//! latency percentile / timer-overhead helpers.

use std::hint::black_box;
use std::time::Instant;

#[derive(Clone, Copy, Debug, Default)]
pub struct MemorySample {
    pub pss_kib: i64,
    pub rss_kib: i64,
    pub private_dirty_kib: i64,
}

impl MemorySample {
    pub fn current() -> Self {
        let mut sample = Self::default();
        if let Ok(rollup) = std::fs::read_to_string("/proc/self/smaps_rollup") {
            for line in rollup.lines() {
                if let Some(val) = parse_kib(line, "Pss:") {
                    sample.pss_kib = val;
                } else if let Some(val) = parse_kib(line, "Rss:") {
                    sample.rss_kib = val;
                } else if let Some(val) = parse_kib(line, "Private_Dirty:") {
                    sample.private_dirty_kib = val;
                }
            }
        }
        if sample.rss_kib == 0
            && let Ok(status) = std::fs::read_to_string("/proc/self/status")
        {
            for line in status.lines() {
                if let Some(val) = parse_kib(line, "VmRSS:") {
                    sample.rss_kib = val;
                    if sample.pss_kib == 0 {
                        sample.pss_kib = val;
                    }
                    break;
                }
            }
        }
        sample
    }

    pub fn delta_from(self, base: Self) -> Self {
        Self {
            pss_kib: self.pss_kib - base.pss_kib,
            rss_kib: self.rss_kib - base.rss_kib,
            private_dirty_kib: self.private_dirty_kib - base.private_dirty_kib,
        }
    }
}

fn parse_kib(line: &str, prefix: &str) -> Option<i64> {
    if !line.starts_with(prefix) {
        return None;
    }
    line.split_whitespace().nth(1)?.parse().ok()
}

/// Measure the per-call overhead of `Instant::now().elapsed()` in nanoseconds.
pub fn measure_timer_overhead_ns() -> f64 {
    const N: usize = 20_000;
    let mut acc = 0u64;
    let start = Instant::now();
    for _ in 0..N {
        let t = Instant::now();
        acc = acc.wrapping_add(black_box(t.elapsed().as_nanos()) as u64);
    }
    black_box(acc);
    start.elapsed().as_nanos() as f64 / N as f64
}

/// Nearest-rank percentile from a sorted non-empty slice of nanosecond timings.
pub fn percentile_u64(sorted: &[u64], pct: f64) -> u64 {
    assert!(!sorted.is_empty());
    let rank = ((pct / 100.0) * sorted.len() as f64).ceil() as usize;
    let idx = rank.saturating_sub(1).min(sorted.len() - 1);
    sorted[idx]
}
