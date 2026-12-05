//! Monotonic clock — the single source of truth for time synchronization.
//!
//! Both ends of a Snapcast connection MUST sample the *same* clock domain or
//! time sync silently produces wrong offsets. This module is that shared
//! source: `snapcast-client` and `snapcast-server` both call [`now_usec`]
//! rather than each carrying their own copy of the platform FFI (which could
//! drift out of sync with no compile error).
//!
//! Matches C++ `std::chrono::steady_clock`:
//! - macOS: `mach_continuous_time` (note: differs from `CLOCK_MONOTONIC` by
//!   ~2 s, so the choice matters), scaled by `mach_timebase_info`.
//! - Linux / other Unix: `CLOCK_MONOTONIC` via `clock_gettime`.
//! - Non-Unix: falls back to wall-clock `SystemTime` (best effort, not strict
//!   monotonic behavior).

/// Current monotonic time in microseconds.
///
/// Equivalent to the C++ `chronos::steadytimeofday` on Unix — microseconds on
/// a monotonic timeline (since boot). On non-Unix targets this is a
/// best-effort wall-clock fallback.
///
/// Use this for cross-endpoint timestamps so client and server agree on the
/// clock domain.
pub fn now_usec() -> i64 {
    monotonic_usec()
}

#[inline]
fn sec_nsec_to_usec(sec: i64, nsec: i64) -> i64 {
    sec.saturating_mul(1_000_000).saturating_add(nsec / 1_000)
}

/// Monotonic microsecond clock.
#[allow(unsafe_code)] // FFI: mach_continuous_time (macOS), clock_gettime (Linux)
fn monotonic_usec() -> i64 {
    #[cfg(target_os = "macos")]
    {
        // macOS: C++ steady_clock uses mach_continuous_time, not CLOCK_MONOTONIC.
        // These differ by ~2s on macOS; we must match the peer's clock exactly.
        unsafe extern "C" {
            fn mach_continuous_time() -> u64;
            fn mach_timebase_info(info: *mut MachTimebaseInfo) -> i32;
        }
        #[repr(C)]
        struct MachTimebaseInfo {
            numer: u32,
            denom: u32,
        }
        static TIMEBASE: std::sync::OnceLock<(u32, u32)> = std::sync::OnceLock::new();
        let (numer, denom) = *TIMEBASE.get_or_init(|| {
            let mut info = MachTimebaseInfo { numer: 0, denom: 0 };
            let rc = unsafe { mach_timebase_info(&mut info) };
            assert_eq!(rc, 0, "mach_timebase_info failed with status {rc}");
            assert!(info.denom != 0, "mach_timebase_info returned denom=0");
            (info.numer, info.denom)
        });
        let ticks = unsafe { mach_continuous_time() };
        let nanos = ticks as i128 * numer as i128 / denom as i128;
        (nanos / 1_000) as i64
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: clock_gettime with CLOCK_MONOTONIC and a valid timespec pointer is sound.
        let rc = unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
        assert_eq!(
            rc,
            0,
            "clock_gettime(CLOCK_MONOTONIC) failed: {}",
            std::io::Error::last_os_error()
        );
        let sec = i64::try_from(ts.tv_sec).expect("CLOCK_MONOTONIC tv_sec out of i64 range");
        let nsec = i64::from(ts.tv_nsec);
        sec_nsec_to_usec(sec, nsec)
    }
    #[cfg(not(unix))]
    {
        use std::time::{SystemTime, UNIX_EPOCH};
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_micros() as i64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn now_usec_is_positive_and_monotonic() {
        let mut prev = now_usec();
        assert!(prev > 0, "clock should be positive: {prev}");
        for _ in 0..128 {
            let cur = now_usec();
            assert!(cur >= prev, "clock must not go backwards: {prev} -> {cur}");
            prev = cur;
        }
    }

    #[test]
    fn sec_nsec_to_usec_avoids_32bit_overflow() {
        let sec = i64::from(i32::MAX);
        let nsec = 999_999_999_i64;
        assert_eq!(sec_nsec_to_usec(sec, nsec), sec * 1_000_000 + 999_999);
    }
}
