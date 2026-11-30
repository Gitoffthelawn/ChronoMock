//! Session zone and instant conversions: offsets, FILETIME, Unix epoch, and their labels.
//!
//! One place for the arithmetic that untouchable rule 2 governs - the moment a user types is local
//! in the session zone, everything internal is UTC, and the zone is always spelled out. These were
//! scattered across the driver, the calculator and the CDP path, which is how the session-zone
//! default drifted into three different answers once (R2-S7).

use chrono_core::{Moment, SessionMomentError};
use chronomock::filetime_utc_to_wall;

pub(crate) fn now_epoch_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// FILETIME ticks (100 ns since 1601) at the Unix epoch (1970-01-01T00:00:00Z), from the one count of days
/// between the two epochs (R5-A11) rather than a second literal beside it.
pub(crate) const FT_UNIX_EPOCH: i64 = chronomock::DAYS_1601_TO_1970 * 86_400 * 10_000_000;

/// The last fake instant a session clock shows, in Unix-epoch ms: the native clamp
/// (`chrono_core::FAKE_WALL_MAX`, a whole second, so the division is exact). A Chromium session's
/// clock and the shim in every page stop here, so the pages, the panel and a natively hooked host all
/// stand at one moment (R4-S8).
pub(crate) const WALL_MAX_MS: i64 = (chrono_core::FAKE_WALL_MAX - FT_UNIX_EPOCH) / 10_000;

/// 1601-01-01T00:00:00Z in Unix-epoch ms: the bottom of the same range. A clock never runs backward, so
/// this is a net under an entry that is already checked, as it is on the native side.
pub(crate) const WALL_MIN_MS: i64 = -FT_UNIX_EPOCH / 10_000;

/// Unix-epoch ms for a session moment (local-in-zone, internally UTC - rule 2), through the same gate
/// the native session holds a moment to (`chrono_core::session_instant`), so the CDP and native paths
/// agree on the instant AND on which moments a session may run at (R4-S7, R4-S9).
pub(crate) fn moment_epoch_ms(local: &str, bias: i32) -> Result<i64, SessionMomentError> {
    let m = Moment { local: local.to_string(), tz_bias_min: Some(bias) };
    let (ft, _) = chrono_core::session_instant(&m)?;
    Ok((ft - FT_UNIX_EPOCH) / 10_000)
}

/// Session-zone wall-clock text for a Unix-epoch ms instant, via the core formatter (one source of
/// truth for the civil half).
pub(crate) fn epoch_ms_to_wall(epoch_ms: i64, bias: i32) -> String {
    let ft = epoch_ms.saturating_mul(10_000).saturating_add(FT_UNIX_EPOCH);
    filetime_utc_to_wall(ft, bias)
}

/// Real UTC now as FILETIME ticks (100 ns since 1601), via std - the driver is not
/// hooked, so this is genuine.
pub(crate) fn now_filetime_utc() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    let d = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    FT_UNIX_EPOCH + d.as_secs() as i64 * 10_000_000 + (d.subsec_nanos() as i64 / 100)
}

/// Format a session bias (minutes, UTC = local + bias) back to a "+HH:MM" zone label - the core's one
/// label ([`chronomock::bias_label`]), which the calculator's own output uses too (R5-A11).
pub(crate) fn format_bias(bias: i32) -> String {
    chronomock::bias_label(bias)
}

/// The name a POSIX `TZ` value gives the session zone. Exactly three letters, because the C runtime
/// takes the first three characters as the name and reads the offset right behind them. Measured on
/// 2026-10-27: under `TZ=CMS-5:30` the C runtime, MSYS2 and jiff all read +05:30, while the `<+0530>`
/// spelling a POSIX reader would prefer left the C runtime at an offset of -00:29 that matches no zone.
pub(crate) const SESSION_ZONE_ABBREVIATION: &str = "CMS";

/// The session zone as a POSIX `TZ` value: the name, then the offset WEST of UTC, which is the Win32 bias
/// itself (UTC = local + bias), in hours and, when there are any, minutes. No daylight saving time,
/// because the session zone has none (untouchable rule 2).
pub(crate) fn posix_tz(bias: i32) -> String {
    let sign = if bias < 0 { "-" } else { "" };
    let (hours, minutes) = (bias.unsigned_abs() / 60, bias.unsigned_abs() % 60);
    if minutes == 0 {
        format!("{SESSION_ZONE_ABBREVIATION}{sign}{hours}")
    } else {
        format!("{SESSION_ZONE_ABBREVIATION}{sign}{hours}:{minutes:02}")
    }
}

/// The session zone in minutes (UTC = local + bias) for a command that named one or did not: the
/// caller's `--zone` when given, else the HOST's offset.
///
/// A named function rather than an `unwrap_or_else` repeated at each site, because it was repeated
/// at each site and the copies drifted: `chrono run` with no `--at` followed the host while `chrono
/// calc`, a relative `--at` and `run --preset` all fell back to UTC. Two halves of one tool then
/// disagreed about what day it is, and in a zone ahead of UTC `--base today` returned YESTERDAY
/// between midnight and the offset (R2-S7). One rule, one place, one test.
pub(crate) fn session_zone_default(named: Option<i32>) -> i32 {
    named.unwrap_or_else(chrono_mech::host_tz_bias_min)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The POSIX offset is the Win32 bias read as hours west: a zone east of UTC has a negative one.
    /// Each value here was read back as the intended zone by the C runtime, MSYS2 and jiff (2026-10-27).
    #[test]
    fn the_posix_zone_is_the_bias_read_as_hours_west() {
        assert_eq!(posix_tz(-330), "CMS-5:30", "+05:30");
        assert_eq!(posix_tz(420), "CMS7", "-07:00");
        assert_eq!(posix_tz(0), "CMS0", "+00:00");
        assert_eq!(posix_tz(-840), "CMS-14", "+14:00, the furthest east");
        assert_eq!(posix_tz(-345), "CMS-5:45", "+05:45");
        assert_eq!(posix_tz(570), "CMS9:30", "-09:30");
        assert_eq!(posix_tz(-5), "CMS-0:05", "a bias under an hour keeps its zero hours");
    }

    /// The Unix epoch on the FILETIME count, now derived from the core's day count (R5-A11), is the
    /// value Windows documents, and the moment that names it is the zero of the Unix-epoch ms the pages
    /// and the panel read. The clock real now goes through the same constant.
    #[test]
    fn the_unix_epoch_is_one_constant_on_both_counts() {
        assert_eq!(FT_UNIX_EPOCH, 116_444_736_000_000_000);
        assert_eq!(moment_epoch_ms("1970-01-01T00:00:00", 0), Ok(0));
        let now = now_filetime_utc();
        let from_ms = now_epoch_ms() * 10_000 + FT_UNIX_EPOCH;
        assert!((now - from_ms).abs() < 10_000_000 * 60, "the two real clocks disagree by more than a minute");
    }

    #[test]
    fn format_bias_maps_common_zones() {
        assert_eq!(format_bias(0), "+00:00");
        assert_eq!(format_bias(-120), "+02:00"); // UTC+2
        assert_eq!(format_bias(300), "-05:00"); // UTC-5
    }

    #[test]
    fn the_session_zone_default_is_the_host_not_utc() {
        // R2-S7. `chrono calc --base today` used to resolve "now" in UTC while `chrono run` beside it
        // already followed the host, so in a zone ahead of UTC the calculator returned YESTERDAY
        // between midnight and the offset - a silent wrong date, the class this project calls
        // inadmissible. An explicit --zone still wins.
        assert_eq!(session_zone_default(Some(-120)), -120, "an explicit zone is never overridden");
        assert_eq!(session_zone_default(Some(0)), 0, "an explicit UTC is a choice, not an absence");
        assert_eq!(
            session_zone_default(None),
            chrono_mech::host_tz_bias_min(),
            "with no zone named, both surfaces read the host's"
        );
    }
}
