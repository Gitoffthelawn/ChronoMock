//! The wall clock's detours.
//!
//! Each fills its out-parameter with the fake instant, or falls back to the original
//! if the anchor is unreadable or the pointer is null.
//!
//! Every read and write through a pointer the application passed in is unaligned (R4-N3). The real
//! functions accept a buffer at any address - a packed structure puts a FILETIME or a SYSTEMTIME on
//! an odd one, and x86 and x64 load and store there without complaint - so the application has done
//! nothing wrong. A plain `*lp = x` on such a pointer is undefined behaviour in Rust, and a debug
//! build of this library checks it and aborts the application on the spot (measured by the
//! misaligned buffers in `crates/cli/tests/hook_integrity.rs`).

use std::ffi::c_void;

use chrono_ctl::{IDX_GLT, IDX_GST, IDX_GSTAFT, IDX_GSTPAFT, IDX_NTQSI, IDX_NTQST};
use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};

use crate::block::bump;
use crate::clock::{compute_fake, compute_fake_precise, i64_to_ft, own_clock, write_systemtime};
use crate::originals::{O_GLT, O_GST, O_GSTAFT, O_GSTPAFT, O_NTQSI, O_NTQST, STATUS_UNSUCCESSFUL};
use crate::zone::cur_tz_bias;


pub(crate) unsafe extern "system" fn h_gstaft(lp: *mut FILETIME) { unsafe {
    bump(IDX_GSTAFT);
    match compute_fake() {
        Some(t) if !lp.is_null() => core::ptr::write_unaligned(lp, i64_to_ft(t)),
        _ => {
            if let Some(o) = O_GSTAFT.get() {
                o(lp)
            }
        }
    }
}}

// The precise wall clock projects from the precise real clock (R5-P2). Its original, when the session is
// gone, computes the time through the exported QPC on 32-bit Windows, hence `own_clock` (R5-F5).
pub(crate) unsafe extern "system" fn h_gstpaft(lp: *mut FILETIME) { unsafe {
    bump(IDX_GSTPAFT);
    match compute_fake_precise() {
        Some(t) if !lp.is_null() => core::ptr::write_unaligned(lp, i64_to_ft(t)),
        _ => {
            if let Some(o) = O_GSTPAFT.get() {
                own_clock(|| o(lp))
            }
        }
    }
}}

pub(crate) unsafe extern "system" fn h_gst(lp: *mut SYSTEMTIME) { unsafe {
    bump(IDX_GST);
    // `done` is false when there is no fake instant, the pointer is null, or the SYSTEMTIME conversion
    // failed (L-3) - in every case defer to the real API rather than leave `*lp` as garbage.
    let done = match compute_fake() {
        Some(t) if !lp.is_null() => write_systemtime(lp, t),
        _ => false,
    };
    if !done
        && let Some(o) = O_GST.get() {
            o(lp);
        }
}}

pub(crate) unsafe extern "system" fn h_glt(lp: *mut SYSTEMTIME) { unsafe {
    bump(IDX_GLT);
    let done = match compute_fake() {
        // local = UTC_fake - Bias (UTC = local + Bias), session zone without DST.
        //
        // Checked, not bare: this crate has overflow-checks off, and a plain subtraction wrapped for
        // every zone east of UTC once the fake clock sat on the clamp - the conversion then failed and
        // this channel fell back to the REAL clock while the UTC channels stayed fake (R2-X7). The
        // clamp now keeps a zone bias of headroom, so this cannot trigger for our own clock - it stays
        // explicit because a caller-set bias is data, and silent wrapping is how it hurt the first time.
        Some(t) if !lp.is_null() => match t.checked_sub(cur_tz_bias() as i64 * 60 * 10_000_000) {
            Some(local) => write_systemtime(lp, local),
            None => false,
        },
        _ => false,
    };
    if !done
        && let Some(o) = O_GLT.get() {
            o(lp);
        }
}}

pub(crate) unsafe extern "system" fn h_ntqst(lp: *mut i64) -> i32 { unsafe {
    bump(IDX_NTQST);
    match compute_fake() {
        Some(t) if !lp.is_null() => {
            core::ptr::write_unaligned(lp, t);
            0 // STATUS_SUCCESS
        }
        // A null output pointer: the real NtQuerySystemTime answers STATUS_ACCESS_VIOLATION. Reporting
        // success while writing nothing would let the caller read whatever was in that memory as a time.
        Some(_) => STATUS_ACCESS_VIOLATION,
        None => O_NTQST.get().map(|o| o(lp)).unwrap_or(STATUS_UNSUCCESSFUL),
    }
}}

/// What the real NtQuerySystemTime answers for a null output pointer.
const STATUS_ACCESS_VIOLATION: i32 = 0xC000_0005u32 as i32;

// NtQuerySystemInformation is a syscall stub, so class SystemTimeOfDayInformation returns the REAL
// system time straight from the kernel, bypassing every user-mode wall detour above. Unlike those,
// this detour is WRAP-AND-PATCH: it calls its OWN original (which fills the whole struct), then
// overwrites only the CurrentTime field with the fake instant - the other fields (BootTime,
// TimeZoneBias, ...) stay real. It calls no other channel's original, so the no-cross-channel
// re-entrancy invariant holds, and the original is a MinHook trampoline, so it does not re-enter here.
//
// SystemTimeOfDayInformation = 3: winternl.h (Windows SDK) - source. CurrentTime at byte offset 8
// (LARGE_INTEGER, 100 ns UTC since 1601, the same clock as NtQuerySystemTime): the SDK and MS Learn
// both declare SYSTEM_TIMEOFDAY_INFORMATION opaque (BYTE Reserved1[48]), so the offset is the
// long-stable community/RE layout (BootTime@0, CurrentTime@8, ...), corroborated by the 48-byte size
// and verified empirically by the p1 baseline (CurrentTime == NtQuerySystemTime). Assessment, not
// source (zasady/03 section 4).
const SYSTEM_TIME_OF_DAY_INFORMATION: i32 = 3;
const TOD_CURRENTTIME_OFFSET: usize = 8;

pub(crate) unsafe extern "system" fn h_ntqsi(class: i32, info: *mut c_void, len: u32, retlen: *mut u32) -> i32 { unsafe {
    let o = match O_NTQSI.get() {
        Some(o) => o,
        None => return STATUS_UNSUCCESSFUL, // no trampoline: the buffer would be left unfilled, so do not report success
    };
    let status = o(class, info, len, retlen); // always call the original: it fills the whole struct
    if class == SYSTEM_TIME_OF_DAY_INFORMATION {
        // Count only time-of-day queries - NtQuerySystemInformation is a multiplexer, so bumping on
        // every class would inflate the audit's notion of how often the app reads time (rule 4).
        bump(IDX_NTQSI);
        // NT_SUCCESS(status) == status >= 0 - the length guard keeps the [8, 16) write in bounds when a
        // caller passes a truncated buffer (honest partial: leave it, never write past its end).
        if status >= 0 && !info.is_null() && len as usize >= TOD_CURRENTTIME_OFFSET + 8
            && let Some(fake) = compute_fake() {
                // None when the core detached - then leave the real CurrentTime the original wrote.
                let p = (info as *mut u8).add(TOD_CURRENTTIME_OFFSET) as *mut i64;
                core::ptr::write_unaligned(p, fake);
            }
    }
    status
}}
