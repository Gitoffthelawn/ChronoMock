//! The session zone.
//!
//! Report the session zone (Bias = tz_bias, no DST, and in the dynamic form DST explicitly
//! disabled) so a target's notion of "which zone am I in" agrees with the shifted GetLocalTime.
//! Every answer carries the session's own name as the standard name. The key name of the dynamic
//! form is a real zone's where the core borrowed one, so ICU can name the zone (ADR-26).

use std::sync::OnceLock;

use chrono_ctl::{
    IDX_FTLFT, IDX_GDTZI, IDX_GTZI, IDX_GTZIFY, IDX_LFTFT, IDX_STSL, IDX_STSLEX, IDX_TLTST, IDX_TLTSTEX,
    set_wide,
};
use chrono_ctl::zone_name::SESSION_ZONE_NAME;
use windows::Win32::Foundation::{ERROR_INVALID_PARAMETER, FILETIME, SetLastError, SYSTEMTIME};
use windows::Win32::System::Time::{
    DYNAMIC_TIME_ZONE_INFORMATION, SystemTimeToFileTime, TIME_ZONE_INFORMATION,
};

use crate::block::bump;
use crate::clock::{ft_to_i64, i64_to_ft, write_systemtime};
use crate::notify::zone_read_again;
use crate::originals::{O_FTLFT, O_GDTZI, O_GTZI, O_GTZIFY, O_LFTFT, O_STSL, O_STSLEX, O_TLTST, O_TLTSTEX};

use crate::watch::detached;

/// The session zone, read once from the block when the hook joins: its bias, and the index of the key name
/// it is handed out under (`chrono_ctl::zone_name`, ADR-26). One cell for both, because both are stable for
/// the whole session and are set in the same breath.
pub(crate) static SESSION_ZONE: OnceLock<(i32, u32)> = OnceLock::new();

pub(crate) fn cur_tz_bias() -> i32 {
    SESSION_ZONE.get().map_or(0, |zone| zone.0)
}

/// The key name the session zone is handed out under: a real zone's at the same offset where the core
/// chose one for ICU to name the zone by, the session's own name otherwise (ADR-26).
fn session_zone_key() -> &'static str {
    chrono_ctl::zone_name::zone_key_name(SESSION_ZONE.get().map_or(chrono_ctl::zone_name::OWN_ZONE_NAME, |zone| zone.1))
}

const TIME_ZONE_ID_INVALID: u32 = 0xFFFF_FFFF;

pub(crate) unsafe extern "system" fn h_gtzi(lp: *mut TIME_ZONE_INFORMATION) -> u32 { unsafe {
    // The C runtimes ask through this one when the hook has them read the zone again (ADR-27).
    if !zone_read_again() {
        bump(IDX_GTZI);
    }
    if detached() {
        return O_GTZI.get().map(|o| o(lp)).unwrap_or(TIME_ZONE_ID_INVALID);
    }
    if !lp.is_null() {
        let mut tzi = TIME_ZONE_INFORMATION { Bias: cur_tz_bias(), ..Default::default() };
        set_wide(&mut tzi.StandardName, SESSION_ZONE_NAME);
        core::ptr::write_unaligned(lp, tzi);
        return 0; // TIME_ZONE_ID_UNKNOWN - the session zone has no DST
    }
    O_GTZI.get().map(|o| o(lp)).unwrap_or(TIME_ZONE_ID_INVALID)
}}

pub(crate) unsafe extern "system" fn h_gdtzi(lp: *mut DYNAMIC_TIME_ZONE_INFORMATION) -> u32 { unsafe {
    bump(IDX_GDTZI);
    if detached() {
        return O_GDTZI.get().map(|o| o(lp)).unwrap_or(TIME_ZONE_ID_INVALID);
    }
    if !lp.is_null() {
        // DynamicDaylightTimeDisabled is TRUE because the session zone has no daylight saving time, and
        // TRUE with both transition dates cleared is how MS Learn says a zone without it is described.
        // FALSE would claim dynamic transition data exists under a registry key that does not. It is
        // also the field a runtime reads to decide whether the zone can be built from Bias alone: the
        // JVM (every line from 8 to the current one) does exactly that when it is TRUE, and otherwise
        // looks the key name up in its own table, misses, and falls back to ActiveTimeBias from the
        // REAL registry, which is how Java kept the host zone under every session. ICU names a
        // whole-hour offset Etc/GMT-N on the same flag, and any other by the key name. .NET, the C
        // runtime and Go do not read the flag.
        let mut d = DYNAMIC_TIME_ZONE_INFORMATION {
            Bias: cur_tz_bias(),
            DynamicDaylightTimeDisabled: 1, // a Win32 BOOLEAN, and 1 is its TRUE
            ..Default::default()
        };
        set_wide(&mut d.StandardName, SESSION_ZONE_NAME);
        set_wide(&mut d.TimeZoneKeyName, session_zone_key());
        core::ptr::write_unaligned(lp, d);
        return 0; // TIME_ZONE_ID_UNKNOWN - the session zone has no DST
    }
    O_GDTZI.get().map(|o| o(lp)).unwrap_or(TIME_ZONE_ID_INVALID)
}}

/// Whether a dynamic zone the caller passed is the one `h_gdtzi` handed out. The session's own key name
/// says so by itself, because no registry has it. A borrowed key is the real zone's too, which a program
/// can name by that key alone or as `EnumDynamicTimeZoneInformation` lists it, and that is a question about
/// the real zone: the zone the hook handed out carries the session's own standard name as well, which no
/// real zone has (ADR-26).
///
/// # Safety
/// `dtzi` must point to a readable `DYNAMIC_TIME_ZONE_INFORMATION`, aligned or not.
unsafe fn names_session_zone(dtzi: *const DYNAMIC_TIME_ZONE_INFORMATION) -> bool { unsafe {
    let zone = core::ptr::read_unaligned(dtzi);
    let key = session_zone_key();
    wide_field_holds(&zone.TimeZoneKeyName, key)
        && (key == SESSION_ZONE_NAME || wide_field_holds(&zone.StandardName, SESSION_ZONE_NAME))
}}

/// Whether a NUL-terminated UTF-16 field holds exactly `text`. Compared in place, without building a
/// string, because a detour does not allocate.
fn wide_field_holds(field: &[u16], text: &str) -> bool {
    let mut expected = text.encode_utf16();
    field.iter().all(|&unit| match expected.next() {
        Some(wanted) => unit == wanted,
        None => unit == 0,
    })
}

// GetTimeZoneInformationForYear gives the rules a zone follows in one year: of the zone the caller names,
// or of the current one when it names none. The Rust `chrono` crate reads the current zone this way and
// no other, so its local time showed this machine's zone under every session (measured 2026-10-27: a
// session at +05:30 printed +01:00). The current zone is the session's, the answer h_gtzi gives, in every
// year, because the session zone has no daylight saving time. The zone h_gdtzi handed out gets the same
// answer: under the session's own name, which no registry knows and the original would fail on, and under
// a borrowed one with the session's standard name, whose real zone the original would answer for with
// that zone's rules of the year, which the session zone does not have (ADR-26). Any other named zone, the
// real zone of a borrowed name among them, is a question about a real zone, and goes through untouched.
pub(crate) unsafe extern "system" fn h_gtzify(
    year: u16,
    dtzi: *const DYNAMIC_TIME_ZONE_INFORMATION,
    tzi: *mut TIME_ZONE_INFORMATION,
) -> i32 { unsafe {
    bump(IDX_GTZIFY);
    let o = match O_GTZIFY.get() {
        Some(o) => o,
        None => return 0,
    };
    if detached() || tzi.is_null() || !(dtzi.is_null() || names_session_zone(dtzi)) {
        return o(year, dtzi, tzi);
    }
    let mut out = TIME_ZONE_INFORMATION { Bias: cur_tz_bias(), ..Default::default() };
    set_wide(&mut out.StandardName, SESSION_ZONE_NAME);
    core::ptr::write_unaligned(tzi, out);
    1
}}

// SystemTimeToTzSpecificLocalTime converts a caller-supplied UTC to local. A NULL zone
// means "the currently active zone" (MS Learn, timezoneapi.h). We substitute the session
// zone (result agrees with GetLocalTime) and pass an explicitly named zone through. For the
// substituted case we compute session-local directly (utc - tz_bias, flat, no DST - the same
// math as GetLocalTime) rather than re-enter the OS. A constructed Ex zone struct made the
// original STtSLTEx fail (measured), so direct math sidesteps the OS zone machinery entirely.

/// Convert a caller-supplied UTC SYSTEMTIME to session-local (utc - tz_bias, flat, no DST)
/// and write it to `local`. Returns false if the UTC could not be converted, so the caller
/// can defer to the original. Shared by the STtSLT and STtSLTEx detours.
///
/// # Safety
/// `utc` must point to a valid SYSTEMTIME and `local` to a valid writable SYSTEMTIME.
unsafe fn write_session_local(utc: *const SYSTEMTIME, local: *mut SYSTEMTIME) -> bool { unsafe {
    let mut ft = FILETIME::default();
    if SystemTimeToFileTime(utc, &mut ft).is_err() {
        return false;
    }
    // Checked like every other bias shift here (R2-X7): the input is the CALLER's time, so a value
    // near the end of the range is data we are handed, and this crate has overflow-checks off.
    // Propagate the SYSTEMTIME conversion result (L-3): on failure the caller defers to the original,
    // never reporting success with `local` left unwritten.
    match ft_to_i64(ft).checked_sub(cur_tz_bias() as i64 * 60 * 10_000_000) {
        Some(shifted) => write_systemtime(local, shifted),
        None => false,
    }
}}

/// Convert a caller-supplied local SYSTEMTIME to session-UTC (local + tz_bias, the inverse
/// of write_session_local) and write it to `utc`. Returns false if the local time could not
/// be converted. Shared by the TzSpecificLocalTimeToSystemTime detours.
///
/// # Safety
/// `local` must point to a valid SYSTEMTIME and `utc` to a valid writable SYSTEMTIME.
unsafe fn write_session_utc(local: *const SYSTEMTIME, utc: *mut SYSTEMTIME) -> bool { unsafe {
    let mut ft = FILETIME::default();
    if SystemTimeToFileTime(local, &mut ft).is_err() {
        return false;
    }
    // Checked like every other bias shift here (R2-X7) - see write_session_local.
    // Propagate the SYSTEMTIME conversion result (L-3): on failure the caller defers to the original.
    match ft_to_i64(ft).checked_add(cur_tz_bias() as i64 * 60 * 10_000_000) {
        Some(shifted) => write_systemtime(utc, shifted),
        None => false,
    }
}}

/// Shift a FILETIME by the session bias: `add` for local->UTC (utc = local + bias), clear for
/// UTC->local (local = utc - bias). The FILETIME conversions carry no zone argument, so they
/// always mean the active zone, which we replace with the flat session zone.
///
/// # Safety
/// `src` and `dst` must be valid, non-null FILETIME pointers, aligned or not.
unsafe fn shift_filetime(src: *const FILETIME, dst: *mut FILETIME, add: bool) -> i32 { unsafe {
    let ticks = ft_to_i64(core::ptr::read_unaligned(src));
    // Out of range means "we cannot express this", reported as failure so the caller falls back to
    // the original, exactly as `write_systemtime` already does (L-3). The arithmetic and the
    // "still a FILETIME" test live in `chrono-ctl` (`shift_ticks_by_bias`), where they can be
    // tested - this crate is a cdylib and has no tests of its own.
    let shifted = match chrono_ctl::shift_ticks_by_bias(ticks, cur_tz_bias(), add) {
        Some(v) => v,
        None => {
            // FALSE means "call GetLastError" to a Win32 caller, and leaving the thread's last error
            // as whatever the previous operation set it to is how a caller ends up reporting an
            // unrelated failure (R2-N16). Say what actually happened.
            SetLastError(ERROR_INVALID_PARAMETER);
            return 0;
        }
    };
    core::ptr::write_unaligned(dst, i64_to_ft(shifted));
    1
}}

// FileTimeToLocalFileTime (UTC -> local) and LocalFileTimeToFileTime (local -> UTC) take no
// zone argument, so they always mean the active zone - always substitute the session zone.
pub(crate) unsafe extern "system" fn h_ftlft(utc: *const FILETIME, local: *mut FILETIME) -> i32 { unsafe {
    bump(IDX_FTLFT);
    if detached() || utc.is_null() || local.is_null() {
        return O_FTLFT.get().map(|o| o(utc, local)).unwrap_or(0);
    }
    shift_filetime(utc, local, false)
}}

pub(crate) unsafe extern "system" fn h_lftft(local: *const FILETIME, utc: *mut FILETIME) -> i32 { unsafe {
    bump(IDX_LFTFT);
    if detached() || local.is_null() || utc.is_null() {
        return O_LFTFT.get().map(|o| o(local, utc)).unwrap_or(0);
    }
    shift_filetime(local, utc, true)
}}

// TzSpecificLocalTimeToSystemTime (+Ex): reverse of the STtSLT detours (local -> UTC). A NULL
// zone means the active zone -> session zone (utc = local + tz_bias). A named zone passes through.
pub(crate) unsafe extern "system" fn h_tltst(
    tzi: *const TIME_ZONE_INFORMATION,
    local: *const SYSTEMTIME,
    utc: *mut SYSTEMTIME,
) -> i32 { unsafe {
    bump(IDX_TLTST);
    let o = match O_TLTST.get() {
        Some(o) => o,
        None => return 0,
    };
    if detached() || !tzi.is_null() || local.is_null() || utc.is_null() {
        return o(tzi, local, utc);
    }
    if write_session_utc(local, utc) {
        1
    } else {
        o(tzi, local, utc)
    }
}}

pub(crate) unsafe extern "system" fn h_tltstex(
    tzi: *const DYNAMIC_TIME_ZONE_INFORMATION,
    local: *const SYSTEMTIME,
    utc: *mut SYSTEMTIME,
) -> i32 { unsafe {
    bump(IDX_TLTSTEX);
    let o = match O_TLTSTEX.get() {
        Some(o) => o,
        None => return 0,
    };
    if detached() || !tzi.is_null() || local.is_null() || utc.is_null() {
        return o(tzi, local, utc);
    }
    if write_session_utc(local, utc) {
        1
    } else {
        o(tzi, local, utc)
    }
}}

pub(crate) unsafe extern "system" fn h_stsl(
    tzi: *const TIME_ZONE_INFORMATION,
    utc: *const SYSTEMTIME,
    local: *mut SYSTEMTIME,
) -> i32 { unsafe {
    bump(IDX_STSL);
    let o = match O_STSL.get() {
        Some(o) => o,
        None => return 0,
    };
    if detached() || !tzi.is_null() || utc.is_null() || local.is_null() {
        return o(tzi, utc, local);
    }
    if write_session_local(utc, local) {
        1
    } else {
        o(tzi, utc, local)
    }
}}

pub(crate) unsafe extern "system" fn h_stslex(
    tzi: *const DYNAMIC_TIME_ZONE_INFORMATION,
    utc: *const SYSTEMTIME,
    local: *mut SYSTEMTIME,
) -> i32 { unsafe {
    bump(IDX_STSLEX);
    let o = match O_STSLEX.get() {
        Some(o) => o,
        None => return 0,
    };
    if detached() || !tzi.is_null() || utc.is_null() || local.is_null() {
        return o(tzi, utc, local);
    }
    if write_session_local(utc, local) {
        1
    } else {
        o(tzi, utc, local)
    }
}}
