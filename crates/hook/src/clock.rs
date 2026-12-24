//! The clocks: the real ones, read past our own detours, and the session's, projected from the anchor.

use std::cell::Cell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};

use chrono_ctl::armed::Clocks;
use chrono_ctl::{clock_fence, Ctl, read_anchor, read_anchor_with, read_clocks_with, read_scale_dur, read_scale_waits, sleep_bias};
use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
use windows::Win32::System::Performance::QueryPerformanceCounter;
use windows::Win32::System::Time::FileTimeToSystemTime;
use windows::Win32::System::WindowsProgramming::{QueryInterruptTime, QueryUnbiasedInterruptTime};
use windows::core::s;

use crate::block::{ctl_ptr, still_ours};
use crate::flags::set_flag;
use crate::limit::SCALE_WAITS;
use crate::originals::{InterruptFn, O_QIT, O_QPC, O_QUIT, O_QUITP};
use crate::watch::detached;

/// `QueryUnbiasedInterruptTimePrecise` as kernelbase exports it, resolved in `install` before any detour
/// exists - the precise clock the anchors stand on, for a session that does not hook it (R5-P2). Not an
/// import: once the channel IS hooked, a direct call would land in our own detour, which is why
/// `real_quitp` prefers the trampoline, exactly as `real_quit` does.
static QUITP_EXPORT: OnceLock<InterruptFn> = OnceLock::new();
/// Whether this session scales the duration axis, read once in `install` (R5-D2). The deadline detours
/// stand in every session now and ask it on every call: without it they convert only an absolute deadline.
pub(crate) static SCALE_DUR: AtomicBool = AtomicBool::new(false);
/// The largest sleep bias this process has answered with, so the interrupt-time channels never step back on
/// a bias read as a lower bound (`chrono_ctl::sleep_bias`, R5-F4).
static SLEEP_BIAS_SEEN: AtomicI64 = AtomicI64::new(0);

/// What `install` reads once, before any detour exists: whether the session scales durations, which the
/// deadline detours ask on every call (R5-D2), whether it scales the limits of object waits as well, which
/// their detours ask, and the precise clock the anchors stand on, resolved in
/// kernelbase while no detour can be in the way (R5-P2) - kernel32 does not export it.
///
/// # Safety
/// Called from `install` only, with `ctl` the session's mapped block.
pub(crate) unsafe fn read_session_clocks(ctl: *const Ctl) { unsafe {
    SCALE_DUR.store(read_scale_dur(ctl), Ordering::Relaxed);
    SCALE_WAITS.store(read_scale_waits(ctl), Ordering::Relaxed);
    if let Ok(kernelbase) = GetModuleHandleA(s!("kernelbase.dll"))
        && let Some(f) = GetProcAddress(kernelbase, s!("QueryUnbiasedInterruptTimePrecise"))
    {
        let _ = QUITP_EXPORT.set(std::mem::transmute::<unsafe extern "system" fn() -> isize, InterruptFn>(f));
    }
}}

/// Real (unbiased) monotonic anchor base - ADR-5. QUIT may be hooked for the duration
/// axis, so prefer the trampoline (the real value) to keep our scaled output from
/// feeding back into the anchor math. Before QUIT is hooked, call it directly.
pub(crate) fn real_quit() -> i64 {
    if let Some(o) = O_QUIT.get() {
        let mut t: u64 = 0;
        unsafe { o(&mut t) };
        t as i64
    } else {
        let mut t: u64 = 0;
        unsafe {
            let _ = QueryUnbiasedInterruptTime(&mut t);
        }
        t as i64
    }
}

/// The real PRECISE unbiased interrupt time - the clock the session's anchors are read from (R5-P2,
/// R5-D31). The precise channels project from it, so a fake `GetSystemTimePreciseAsFileTime` moves with the
/// timer hardware instead of standing still for a whole timer interrupt times the speed.
///
/// The trampoline when the channel is hooked (R5-F4), the export resolved in `install` otherwise - never an
/// import, which would lead into our own detour. Read under `own_clock`, because on 32-bit Windows the
/// system computes it through the EXPORTED `RtlQueryPerformanceCounter`, where the QPC detour stands under
/// `--scale-qpc` (R5-F5). An export that cannot be found - Windows before 10, which the package does not
/// support - falls back to the plain clock: the resolution of before, never a wrong reading.
pub(crate) fn real_quitp() -> i64 {
    let read = || -> Option<i64> {
        let f = O_QUITP.get().or(QUITP_EXPORT.get())?;
        let mut t: u64 = 0;
        unsafe { f(&mut t) };
        Some(t as i64)
    };
    match own_clock(read) {
        Some(t) => {
            // The clock may come from the time-stamp counter, which nothing orders: it has to be read
            // before a seqlock reader's second look at `seq` (`chrono_ctl::clock_fence`).
            clock_fence();
            t
        }
        None => real_quit(),
    }
}

/// The real interrupt time, which counts sleep (`QueryInterruptTime`), through its trampoline when hooked.
/// Read only beside the plain unbiased time, to learn how long the machine has slept (R5-F4).
fn real_qit() -> i64 {
    match O_QIT.get() {
        Some(o) => {
            let mut t: u64 = 0;
            unsafe { o(&mut t) };
            t as i64
        }
        None => (unsafe { QueryInterruptTime() }) as i64,
    }
}

/// How long the machine has slept since it started, as this process last saw it or more - never less, so
/// an interrupt-time channel never steps back on a bias read as a lower bound (`chrono_ctl::sleep_bias`).
/// A shared word every core only reads, written once per wake-up.
pub(crate) fn sleep_bias_now() -> i64 {
    let measured = sleep_bias(real_quit, real_qit);
    let seen = SLEEP_BIAS_SEEN.load(Ordering::Relaxed);
    if measured > seen {
        SLEEP_BIAS_SEEN.fetch_max(measured, Ordering::Relaxed).max(measured)
    } else {
        seen
    }
}

thread_local! {
    /// Raised while this thread runs a call of the hook's OWN into a system clock (R5-F5). On 32-bit
    /// Windows, `RtlGetSystemTimePrecise` and `RtlGetInterruptTimePrecise` call the EXPORTED
    /// `RtlQueryPerformanceCounter` (disassembled 2026-10-14), which is where the QPC detour stands under
    /// `--scale-qpc`. Without the flag the precise clock the anchors stand on came back scaled, and the
    /// application's own precise wall clock, handed to the system once the session let it go, stayed ahead
    /// of the real one by everything the QPC axis had gained - measured 200 s after a 3 s session at x60
    /// (tools/probes/r5/fala3/f5.ps1). The QPC detour hands such a call to the system untouched and uncounted.
    pub(crate) static OWN_CLOCK: Cell<bool> = const { Cell::new(false) };
}

/// Run `f`, a call of the hook's own into a system clock, with `OWN_CLOCK` raised - only when the QPC
/// detour stands, because otherwise there is nothing to step past and the thread-local write is skipped.
pub(crate) fn own_clock<R>(f: impl FnOnce() -> R) -> R {
    if O_QPC.get().is_none() {
        return f();
    }
    let _back = set_flag(&OWN_CLOCK, true);
    f()
}

/// The real `QueryPerformanceCounter`, through the trampoline. Only the release reads it, and only a
/// hooked counter has anything to release - an unhooked one is never answered from `RELEASED` - so
/// without the trampoline the answer is 0 rather than a second road to the export.
pub(crate) fn real_qpc() -> i64 {
    match O_QPC.get() {
        Some(o) => {
            let mut t: i64 = 0;
            unsafe { o(&mut t) };
            t
        }
        None => 0,
    }
}

pub(crate) fn compute_fake() -> Option<i64> {
    fake_now_and_dur_m().map(|(fake, _)| fake)
}

/// The fake wall clock from the PRECISE real clock, for the precise wall channel (R5-P2). The other wall
/// channels stay on the plain clock, as Windows' own do: the precise reading is never behind the plain one
/// at the same moment, and ahead of it by at most one delayed timer interrupt times the speed.
pub(crate) fn compute_fake_precise() -> Option<i64> {
    fake_now_by(real_quitp).map(|(fake, _)| fake)
}

/// The fake wall clock AND the duration multiplier, from ONE anchor snapshot.
///
/// `compute_fake` and `dur_multiplier` each open their own seqlock transaction, so a caller needing
/// both read the block twice and paid for it twice. The cost is the smaller half. The larger half is
/// that `set_multiplier` can land BETWEEN the two reads, and then an absolute timer due date is
/// scaled by a rate that does not belong to the `fake_now` it was measured against - the two halves
/// of one answer taken from two different clocks. `read_dur` and `read_qpc` exist precisely so a
/// multiplier and its base cannot drift apart on the duration and QPC axes - the class-C timers were
/// the one place left where they still could.
///
/// The multiplier comes back as the DURATION multiplier (never below 1, untouchable rule 3), which is
/// what every caller of this pair wants: a frozen wall clock must not freeze a timer.
pub(crate) fn fake_now_and_dur_m() -> Option<(i64, i64)> {
    fake_now_by(real_quit)
}

/// `fake_now_and_dur_m` from the real clock `clock`: the plain one for every channel but the precise ones.
fn fake_now_by(clock: fn() -> i64) -> Option<(i64, i64)> {
    if detached() {
        return None; // core gone: wall detours fall through to the real value
    }
    let p = ctl_ptr()? as *const Ctl;
    // The clock inside the anchor's own window (R4-S3), so a rate change cannot land between them and
    // pair the old anchor with an instant the new one covers - the wall would step back by that much.
    let ((a_fake, a_real, m), now) = unsafe { read_anchor_with(p, clock) };
    if !still_ours(p) {
        return None; // the block was reclaimed by another session mid-read (R2-S6): real time
    }
    // The projection itself lives in `chrono-ctl`, and is the SAME call the mechanism makes for its
    // own `state` reporting. It used to be this formula written out twice, in two crates, with a
    // comment asking that the copies be kept in step - a guard in prose is not a guard (rule 12),
    // and a difference between them is the tool lying about its own clock.
    Some((chrono_ctl::fake_wall_at(a_fake, a_real, now, m), m.max(1)))
}

/// Every clock of the session with its rates, for setting a timer (`chrono_ctl::armed`), or `None` when the
/// session is over and the arguments go to Windows as they came.
pub(crate) fn session_clocks() -> Option<Clocks> {
    if detached() { None } else { clocks_in_the_block() }
}

/// `session_clocks` whether the core still runs or not, for the watcher as it lets the program go. `None` when
/// the block has another session's clock by now (R2-S6).
///
/// A length of time runs at the session's speed only under `--scale-duration` (`relative_rate`), and the
/// session's own clock for it is then the real one.
pub(crate) fn clocks_in_the_block() -> Option<Clocks> {
    let p = ctl_ptr()? as *const Ctl;
    // SAFETY: the block stays mapped for as long as the process lives.
    let ((a_fake, a_real, m), lengths, real) = unsafe { read_clocks_with(p, real_quit) };
    if !still_ours(p) {
        return None;
    }
    let wall = chrono_ctl::fake_wall_at(a_fake, a_real, real, m);
    let wall_m = m.max(1);
    let session = if SCALE_DUR.load(Ordering::Relaxed) { lengths.quit_at(real, 0) } else { real };
    Some(Clocks { real, session, wall, wall_m, length_m: relative_of(wall_m) })
}

/// The real `QueryPerformanceCounter`: through the trampoline when the counter is hooked, the export when
/// it is not - never the detour, so the value is the system's own whatever the session does to the
/// counter. `real_qpc` answers 0 without the trampoline, for the release, which has nothing to do then.
pub(crate) fn real_counter() -> i64 {
    let mut t: i64 = 0;
    // SAFETY: both write one counter value to a local that lives through the call.
    unsafe {
        match O_QPC.get() {
            Some(o) => {
                o(&mut t);
            }
            None => {
                let _ = QueryPerformanceCounter(&mut t);
            }
        }
    }
    t
}

/// Current multiplier from the anchor (the wall-clock speed factor).
fn cur_m() -> i64 {
    match ctl_ptr() {
        // Ownership checked after the read, like compute_fake: a reclaimed block must not lend this
        // target another session's rate either (R2-S6). Falling back to 1 = real speed.
        Some(p) => {
            let m = unsafe { read_anchor(p as *const Ctl).2 };
            if still_ours(p as *const Ctl) {
                m
            } else {
                1
            }
        }
        None => 1,
    }
}

/// Duration multiplier: never below 1, so the monotonic clock keeps advancing even
/// when the wall clock is frozen (M = 0) - untouchable rule 3 (duration is monotonic
/// unconditionally).
pub(crate) fn dur_multiplier() -> i64 {
    cur_m().max(1)
}

/// The rate a LENGTH of time is divided by - a delay, a timer's relative due, its period: the session's
/// under `--scale-duration`, 1 without it (R5-D2). The deadline detours stand in every session, and a
/// session that did not ask for the duration axis must not have its `Sleep` shortened through
/// `NtDelayExecution`, where every `Sleep` ends.
pub(crate) fn relative_rate() -> i64 {
    if SCALE_DUR.load(Ordering::Relaxed) { dur_multiplier() } else { 1 }
}

/// `relative_rate` for a caller that already holds the duration multiplier `m` from its own snapshot of the
/// anchor, so the rate and the clock it is applied with come from one read (`fake_now_and_dur_m`).
pub(crate) fn relative_of(m: i64) -> i64 {
    if SCALE_DUR.load(Ordering::Relaxed) { m } else { 1 }
}

pub(crate) fn i64_to_ft(t: i64) -> FILETIME {
    FILETIME {
        dwLowDateTime: (t as u64 & 0xFFFF_FFFF) as u32,
        dwHighDateTime: ((t as u64) >> 32) as u32,
    }
}

pub(crate) fn ft_to_i64(ft: FILETIME) -> i64 {
    (((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64) as i64
}

/// Convert a fake UTC FILETIME (100 ns ticks) into `*lp` as a SYSTEMTIME. Returns whether it wrote
/// `*lp`: `false` means `FileTimeToSystemTime` rejected the instant (e.g. a moment near the FILETIME
/// boundary shifted by a large `tz_bias`), and the caller must defer to the real API rather than leave
/// `*lp` holding uninitialized garbage while claiming success (L-3).
///
/// # Safety
/// `lp` must be a valid, writable pointer to a `SYSTEMTIME`, aligned or not.
pub(crate) unsafe fn write_systemtime(lp: *mut SYSTEMTIME, ft_ticks: i64) -> bool { unsafe {
    let ft = i64_to_ft(ft_ticks);
    let mut st = SYSTEMTIME::default();
    if FileTimeToSystemTime(&ft, &mut st).is_ok() {
        core::ptr::write_unaligned(lp, st);
        true
    } else {
        false
    }
}}
