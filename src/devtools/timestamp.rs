//! Log rows only need the local time of day. Format it into the row's buffer directly.
use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

pub(super) struct Timestamp(pub(super) SystemTime);

impl fmt::Display for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (seconds, millis) = split(self.0);
        let (h, m, s) = local_time(seconds).unwrap_or_else(|| utc_time(seconds));
        write!(f, "[{h:02}:{m:02}:{s:02}.{millis:03}]")
    }
}

// Floor before the epoch too, so one nanosecond before midnight displays .999.
fn split(time: SystemTime) -> (i128, i128) {
    let nanos = match time.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_nanos() as i128,
        Err(e) => -(e.duration().as_nanos() as i128),
    };
    (
        nanos.div_euclid(1_000_000_000),
        nanos.rem_euclid(1_000_000_000) / 1_000_000,
    )
}

fn utc_time(seconds: i128) -> (i32, i32, i32) {
    let t = seconds.rem_euclid(86_400) as i32;
    (t / 3600, t / 60 % 60, t % 60)
}

#[cfg(all(unix, not(target_arch = "wasm32")))]
mod unix {
    use std::sync::atomic::{AtomicU64, Ordering};

    /// Re-check the host time zone at most once per interval so long-running apps pick up
    /// `/etc/localtime` or `TZ` changes on glibc without calling `tzset()` on every log row.
    pub(super) const TZ_REFRESH_INTERVAL_SECS: u64 = 5;

    pub(super) struct RefreshGate {
        last_refresh_sec: AtomicU64,
    }

    impl RefreshGate {
        const UNINITIALIZED: u64 = u64::MAX;

        pub(super) const fn new() -> Self {
            Self {
                last_refresh_sec: AtomicU64::new(Self::UNINITIALIZED),
            }
        }

        pub(super) fn refresh_if_due(
            &self,
            now_sec: u64,
            interval_secs: u64,
            refresh: impl FnOnce(),
        ) -> bool {
            let now_sec = now_sec.min(Self::UNINITIALIZED - 1);
            let last = self.last_refresh_sec.load(Ordering::Relaxed);
            if last != Self::UNINITIALIZED && now_sec.saturating_sub(last) < interval_secs {
                return false;
            }
            if self
                .last_refresh_sec
                .compare_exchange(last, now_sec, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
            {
                refresh();
                return true;
            }
            false
        }
    }

    static TZ_REFRESH: RefreshGate = RefreshGate::new();

    #[cfg(any(target_os = "linux", target_os = "android"))]
    #[allow(unsafe_code)]
    fn monotonic_secs() -> u64 {
        let mut ts = std::mem::MaybeUninit::uninit();
        // SAFETY: clock_gettime writes to the caller's timespec and returns 0 on success.
        if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC_COARSE, ts.as_mut_ptr()) } == 0 {
            // SAFETY: clock_gettime returned 0, so ts is initialized.
            let ts = unsafe { ts.assume_init() };
            if let Ok(secs) = u64::try_from(ts.tv_sec) {
                return secs;
            }
        }
        instant_secs()
    }

    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    fn monotonic_secs() -> u64 {
        instant_secs()
    }

    fn instant_secs() -> u64 {
        use std::sync::OnceLock;
        use std::time::Instant;

        static START: OnceLock<Instant> = OnceLock::new();
        START.get_or_init(Instant::now).elapsed().as_secs()
    }

    pub(super) fn local_time(seconds: i128) -> Option<(i32, i32, i32)> {
        local_time_at(
            seconds,
            &TZ_REFRESH,
            monotonic_secs(),
            TZ_REFRESH_INTERVAL_SECS,
        )
    }

    #[allow(unsafe_code)]
    unsafe extern "C" {
        fn tzset();
    }

    #[allow(unsafe_code)]
    pub(super) fn local_time_at(
        seconds: i128,
        gate: &RefreshGate,
        now_sec: u64,
        interval_secs: u64,
    ) -> Option<(i32, i32, i32)> {
        let seconds: libc::time_t = seconds.try_into().ok()?;
        gate.refresh_if_due(now_sec, interval_secs, || {
            // SAFETY: POSIX/glibc/musl/BSD serialize tzset() and localtime_r() internally;
            // refreshing periodically reloads `/etc/localtime` and `TZ` updates on glibc.
            unsafe { tzset() };
        });
        let mut time = std::mem::MaybeUninit::uninit();
        // SAFETY: localtime_r writes to the caller's tm and returns null on failure.
        let time = unsafe { libc::localtime_r(&seconds, time.as_mut_ptr()).as_ref()? };
        Some((time.tm_hour, time.tm_min, time.tm_sec))
    }
}

#[cfg(all(unix, not(target_arch = "wasm32")))]
fn local_time(seconds: i128) -> Option<(i32, i32, i32)> {
    unix::local_time(seconds)
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn local_time(seconds: i128) -> Option<(i32, i32, i32)> {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{
        FileTimeToSystemTime, SystemTimeToTzSpecificLocalTimeEx,
    };
    // FILETIME counts 100 ns ticks since 1601. Use the time zone rules at the log instant.
    let ticks = u64::try_from((seconds + 11_644_473_600) * 10_000_000).ok()?;
    let file_time = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    // SAFETY: both calls write to distinct live structures. A null zone selects the host zone.
    unsafe {
        if FileTimeToSystemTime(&file_time, &mut utc) == 0
            || SystemTimeToTzSpecificLocalTimeEx(std::ptr::null(), &utc, &mut local) == 0
        {
            return None;
        }
    }
    Some((
        local.wHour.into(),
        local.wMinute.into(),
        local.wSecond.into(),
    ))
}

// The previous wasm build did not enable browser timezone bindings.
#[cfg(not(any(windows, all(unix, not(target_arch = "wasm32")))))]
fn local_time(_: i128) -> Option<(i32, i32, i32)> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn fraction_is_relative_to_the_previous_second_on_both_sides_of_the_epoch() {
        assert_eq!(split(UNIX_EPOCH - Duration::from_micros(1)), (-1, 999));
        assert_eq!(split(UNIX_EPOCH - Duration::from_millis(1001)), (-2, 999));
        assert_eq!(split(UNIX_EPOCH + Duration::from_micros(10999)), (0, 10));
        assert_eq!(utc_time(-1), (23, 59, 59));
        assert_eq!(utc_time(86401), (0, 0, 1));
    }

    #[test]
    fn rows_use_the_log_instant_with_zero_padded_milliseconds() {
        let label = Timestamp(UNIX_EPOCH + Duration::from_millis(7)).to_string();
        assert_eq!(label.len(), 14);
        assert!(label.starts_with('[') && label.ends_with(".007]"));
        let start = UNIX_EPOCH + Duration::from_secs(1685000000);
        let (h, m, s) = local_time(1685000000).unwrap_or_else(|| utc_time(1685000000));
        assert_eq!(
            Timestamp(start).to_string(),
            format!("[{h:02}:{m:02}:{s:02}.000]")
        );
    }

    #[cfg(all(unix, not(target_arch = "wasm32")))]
    #[test]
    fn unix_refresh_gate_throttles_until_interval_elapses() {
        let gate = unix::RefreshGate::new();
        let interval = unix::TZ_REFRESH_INTERVAL_SECS;
        let mut calls = 0u32;

        assert!(gate.refresh_if_due(0, interval, || calls += 1));
        assert_eq!(calls, 1);

        for t in 0..interval {
            assert!(!gate.refresh_if_due(t, interval, || calls += 1));
        }
        assert_eq!(calls, 1);

        assert!(gate.refresh_if_due(interval, interval, || calls += 1));
        assert_eq!(calls, 2);

        // Non-monotonic input must not spuriously refresh.
        assert!(!gate.refresh_if_due(interval - 1, interval, || calls += 1));
        assert_eq!(calls, 2);

        // Boundary near u64::MAX must clamp rather than colliding with the uninitialized sentinel.
        assert!(gate.refresh_if_due(u64::MAX, interval, || calls += 1));
        assert!(!gate.refresh_if_due(u64::MAX, interval, || calls += 1));
        assert_eq!(calls, 3);
    }

    #[cfg(all(unix, not(target_arch = "wasm32")))]
    #[test]
    fn unix_reloads_timezone_after_refresh_interval() {
        let exe = std::env::current_exe().expect("test executable path");
        let output = std::process::Command::new(exe)
            .args([
                "--exact",
                "devtools::timestamp::tests::unix_reloads_timezone_child",
                "--ignored",
                "--test-threads=1",
                "--nocapture",
            ])
            .env("TZ", "CET-1")
            .env("TUI_LIPAN_TZ_CHILD", "1")
            .output()
            .expect("spawn timezone refresh child test");
        assert!(
            output.status.success(),
            "child test failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[cfg(all(unix, not(target_arch = "wasm32")))]
    #[allow(unsafe_code)]
    #[test]
    #[ignore = "invoked in an isolated subprocess by unix_reloads_timezone_after_refresh_interval"]
    fn unix_reloads_timezone_child() {
        if std::env::var_os("TUI_LIPAN_TZ_CHILD").is_none() {
            return;
        }

        // 2024-01-15 16:00:00 UTC -> 17:00 CET (UTC+1), 11:00 EST (UTC-5).
        let instant = 1_705_334_400_i128;
        let gate = unix::RefreshGate::new();
        let interval = unix::TZ_REFRESH_INTERVAL_SECS;

        assert_eq!(
            unix::local_time_at(instant, &gate, 0, interval),
            Some((17, 0, 0))
        );

        // SAFETY: this isolated subprocess runs only this test (`--exact --test-threads=1`),
        // so the test harness main thread is parked waiting for completion and no other thread
        // reads or mutates the process environment.
        unsafe { std::env::set_var("TZ", "EST5") };

        // On glibc, localtime_r keeps the cached zone until tzset() runs, confirming we do not
        // invoke tzset() on every formatted row before the refresh interval elapses.
        #[cfg(target_env = "gnu")]
        assert_eq!(
            unix::local_time_at(instant, &gate, interval - 1, interval),
            Some((17, 0, 0))
        );

        assert_eq!(
            unix::local_time_at(instant, &gate, interval, interval),
            Some((11, 0, 0))
        );
        assert_eq!(
            Timestamp(UNIX_EPOCH + Duration::from_secs(instant as u64)).to_string(),
            "[11:00:00.000]"
        );
    }
}
