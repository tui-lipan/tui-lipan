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
#[allow(unsafe_code)]
fn local_time(seconds: i128) -> Option<(i32, i32, i32)> {
    let seconds: libc::time_t = seconds.try_into().ok()?;
    let mut time = std::mem::MaybeUninit::uninit();
    // SAFETY: localtime_r writes to the caller's tm and returns null on failure.
    let time = unsafe { libc::localtime_r(&seconds, time.as_mut_ptr()).as_ref()? };
    Some((time.tm_hour, time.tm_min, time.tm_sec))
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
}
