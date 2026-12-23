//! The duration axis (opt-in), and how it runs on once the session has let the process go.
//!
//! Only installed when scale_duration is set. The anchor (`dur_tick_offset`, `dur_quit_c0`, `dur_q0`)
//! lives in the shared `Ctl`, initialized by the core in `prepare` and REBASED on every `set_multiplier`
//! so a speed change never rewinds the axis (H-1, untouchable rule 3). Each detour reads the base, the
//! multiplier AND the trampoline QUIT in one `read_dur_with` window (R4-S3), then asks where the watcher
//! let the process go (`RELEASE_AT_QUIT`, F6), in that order. The tick count is that QUIT in milliseconds
//! plus the session's offset (F4). `m` is clamped to >= 1 inside `dur_quit_at`, so the axis keeps
//! advancing even when the wall clock is frozen.

use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicI64, Ordering};

use chrono_ctl::frame_stats::stamp_on_counter;
use chrono_ctl::{
    anchor_write_in_progress, clock_fence, Ctl, IDX_GFS, IDX_GTC, IDX_GTC64, IDX_QIT, IDX_QITP, IDX_QPC, IDX_QUIT,
    IDX_QUITP, IDX_TIMEGETTIME, read_dur, read_dur_with, read_qpc, read_qpc_with, release_axes,
    release_margin_qpc, RELEASE_MARGIN_QUIT, ReleasedAxes,
};
use windows::Win32::System::Performance::QueryPerformanceFrequency;

use crate::log;
use crate::block::{bump, ctl_ptr, still_ours};
use crate::clock::{OWN_CLOCK, own_clock, real_qpc, real_quit, real_quitp, SCALE_DUR, sleep_bias_now};
use crate::flags::read_flag;
use crate::originals::{
    FrameStatistics, InterruptFn, O_FRAME_STATS, O_QIT, O_QITP, O_QPC, O_QUIT, O_QUITP, O_TICK, O_TICK32, O_TICK32_KB, O_TICK_KB,
    O_TIMEGETTIME, QpcFn, Tick32Fn, TickFn,
};
use crate::watch::detached;

/// Where the duration axes stood when the core went away, set once by the watcher. `None` for as long
/// as the session holds, and for good when the block had already been reclaimed by the time the watcher
/// read it - then the detours hand back the real value, as they all did before 2026-09-24.
static RELEASED: OnceLock<ReleasedAxes> = OnceLock::new();

/// The real QUIT from which this process's duration axes run at the real rate, 0 while the session holds
/// it (R4/10a, F6). Published by the watcher the moment it reads the clock, before anything else.
static RELEASE_AT_QUIT: AtomicI64 = AtomicI64::new(0);

/// The real QPC counterpart of [`RELEASE_AT_QUIT`].
static RELEASE_AT_QPC: AtomicI64 = AtomicI64::new(0);

/// Let the duration axes go, for good, before the flag that sends every detour to its released branch
/// goes up (untouchable rule 3, `chrono_ctl::release_axes`).
///
/// Runs on the watcher, once, after the core is gone - so nothing writes the anchors any more and the
/// read cannot race a rate change. What it can race is a NEW core reclaiming the block, which zeroes it:
/// ownership is checked after the read (R2-S6), and a block that is no longer ours releases nothing, so
/// the detours fall back to the real value. Unreachable today by the measurement kept at `still_ours`,
/// and stated because it is the one road left to the old snap-back.
///
/// What it does race is a detour that found the session holding and is answering from the anchor. Each
/// axis is let go at an instant a margin after the watcher's clock (`RELEASE_MARGIN_QUIT`), published
/// right after that clock is read, and the detour reads the published instant after its own clock: an
/// instant it sees, it obeys, computing the released line from its own snapshot of the anchor (which no
/// one writes any more), and one it does not see yet lies more than the margin after its clock. Until
/// 2026-10-01 the axes were let go at the watcher's clock itself, and a detour that had taken the session
/// branch a moment before answered at the session rate past it - the next read, on the released line,
/// was lower by that moment times the rate less one (R4/10a, F6). At a clean end the core has already
/// put the rate to 1, so the two lines were one there, and only a core that died left the window open.
pub(crate) fn release_duration_axes() {
    let Some(p) = ctl_ptr() else {
        return;
    };
    let p = p as *const Ctl;
    let released_at = real_quit().saturating_add(RELEASE_MARGIN_QUIT);
    RELEASE_AT_QUIT.store(released_at, Ordering::SeqCst);
    let mut frequency: i64 = 0;
    let _ = unsafe { QueryPerformanceFrequency(&mut frequency) };
    let qpc_released_at = real_qpc().saturating_add(release_margin_qpc(frequency));
    RELEASE_AT_QPC.store(qpc_released_at, Ordering::SeqCst);
    let (dur, qpc) = unsafe { (read_dur(p), read_qpc(p)) };
    if unsafe { anchor_write_in_progress(p) } {
        // The core died between the two halves of a rate change, so the reads above gave up waiting and
        // took the fields as they stand. The order of the stores keeps that mix running forward (R4-N5),
        // and this line is how anyone reading the log learns the release came from it.
        log("[chrono_hook] the core stopped in the middle of an anchor write - axes released from a partly written anchor");
    }
    if still_ours(p) {
        let _ = RELEASED.set(release_axes(dur, qpc, released_at, qpc_released_at));
    }
}

/// `GetTickCount64` after the session let go of this process, or `None` while it holds it (and when
/// nothing could be released).
fn released_tick() -> Option<u64> {
    RELEASED.get().map(|r| r.tick_at(real_quit()))
}

/// `QueryUnbiasedInterruptTime` after the session let go of this process, as `released_tick`.
fn released_quit() -> Option<i64> {
    RELEASED.get().map(|r| r.quit_at(real_quit()))
}

/// The duration axes as the session answers them now: the anchor and the real QUIT read in one window,
/// and the instant this process was let go at, read after that clock (0 while the session holds it).
///
/// # Safety
/// `p` must be the session's mapped control block.
#[inline]
unsafe fn dur_now(p: *const Ctl) -> (chrono_ctl::DurAnchor, i64, i64) { unsafe {
    let (dur, real) = read_dur_with(p, real_quit);
    (dur, real, RELEASE_AT_QUIT.load(Ordering::Acquire))
}}

/// The scaled GetTickCount64, falling back to `original` (the body this detour replaced) once the
/// session is gone. Shared by the kernel32 and the kernelbase detour, which differ only in that body.
///
/// Absolute on purpose: while the session holds, the answer comes from the anchors and `original` is
/// never called, so a kernel32 copy that calls into kernelbase's cannot reach the second detour and
/// count one read twice (`ChannelModule::KernelBaseAndKernel32`).
///
/// # Safety
/// `original` must hold this channel's trampoline, if anything.
unsafe fn tick64_or(original: &OnceLock<TickFn>) -> u64 { unsafe {
    bump(IDX_GTC64);
    // Once the session has let go: on from where the axis stood (rule 3), the real value only when
    // nothing could be released.
    let after = || released_tick().unwrap_or_else(|| original.get().map(|o| o()).unwrap_or(0));
    if detached() {
        return after();
    }
    match ctl_ptr() {
        Some(p) => {
            let (dur, real, released_at) = dur_now(p as *const Ctl);
            let fake = dur.tick_at(real, released_at);
            // Ownership checked after the read (R2-S6): a reclaimed block would hand this target
            // another session's duration base, which reads as the axis jumping.
            if still_ours(p as *const Ctl) {
                fake
            } else {
                after()
            }
        }
        None => original.get().map(|o| o()).unwrap_or(0),
    }
}}

/// GetTickCount (32-bit): the low 32 bits of the SAME scaled millisecond count as
/// GetTickCount64 (the same QUIT and offset), so a target comparing the two sees them
/// agree. Wraps at 2^32 ms like the real one - and sooner under acceleration - which is the
/// honest behavior of a fast 32-bit counter - callers handle the wrap with unsigned deltas.
///
/// # Safety
/// `original` must hold this channel's trampoline, if anything.
unsafe fn tick32_or(original: &OnceLock<Tick32Fn>) -> u32 { unsafe {
    bump(IDX_GTC);
    // The low 32 bits of the released 64-bit axis, exactly as in session.
    let after = || released_tick().map(|t| t as u32).unwrap_or_else(|| original.get().map(|o| o()).unwrap_or(0));
    if detached() {
        return after();
    }
    match ctl_ptr() {
        Some(p) => {
            let (dur, real, released_at) = dur_now(p as *const Ctl);
            let fake = dur.tick_at(real, released_at) as u32;
            if still_ours(p as *const Ctl) {
                fake
            } else {
                after()
            }
        }
        None => original.get().map(|o| o()).unwrap_or(0),
    }
}}

pub(crate) unsafe extern "system" fn h_tick() -> u64 { unsafe { tick64_or(&O_TICK) } }
pub(crate) unsafe extern "system" fn h_tick_kb() -> u64 { unsafe { tick64_or(&O_TICK_KB) } }
pub(crate) unsafe extern "system" fn h_tick32() -> u32 { unsafe { tick32_or(&O_TICK32) } }
pub(crate) unsafe extern "system" fn h_tick32_kb() -> u32 { unsafe { tick32_or(&O_TICK32_KB) } }

/// `QueryUnbiasedInterruptTime` once the session has let go: on from where the axis stood (rule 3), the
/// real call when nothing could be released or there is nowhere to write the answer.
///
/// # Safety
/// `lp` is the caller's out pointer, null or writable, as the API itself requires.
unsafe fn quit_after_session(lp: *mut u64) -> i32 { unsafe {
    match released_quit() {
        Some(v) if !lp.is_null() => {
            core::ptr::write_unaligned(lp, v as u64);
            1
        }
        _ => O_QUIT.get().map(|o| o(lp)).unwrap_or(0),
    }
}}

pub(crate) unsafe extern "system" fn h_quit(lp: *mut u64) -> i32 { unsafe {
    bump(IDX_QUIT);
    if detached() {
        return quit_after_session(lp);
    }
    if !lp.is_null() {
        match ctl_ptr() {
            Some(p) => {
                let (dur, real, released_at) = dur_now(p as *const Ctl);
                let fake = dur.quit_at(real, released_at) as u64;
                if !still_ours(p as *const Ctl) {
                    return quit_after_session(lp);
                }
                core::ptr::write_unaligned(lp, fake);
            }
            // No control block (unreachable: CTL_PTR is set before these hooks install) - defer to the
            // real value rather than fake a zero.
            None => return O_QUIT.get().map(|o| o(lp)).unwrap_or(0),
        }
    }
    1 // nonzero BOOL = success
}}

// The interrupt-time clocks (R5-F4, R5-D30, R5-D33): QueryInterruptTime, QueryInterruptTimePrecise and
// QueryUnbiasedInterruptTimePrecise, kernelbase's own code (kernel32 exports none of them). They ride the
// duration axis like QUIT, so a process that reads one of them beside the tick count sees one speed - the
// Chromium engine of WebView2 imports the third and used to read it real under a scaled tick count.
//
// The unbiased pair is the fake QUIT from the plain or the precise real clock. The interrupt-time pair adds
// the real time the machine has slept since it started: the interrupt time counts sleep and the unbiased
// one does not, and the session never multiplies sleep by its speed (ADR-5), so the fake pair keeps exactly
// the real difference. After the session they carry on from where the axis stood, like QUIT (ADR-14).

/// One interrupt-time channel: the fake QUIT at `clock`, plus the sleep bias when `with_sleep`, or the
/// original's own answer when nothing can be faked (a null pointer, a reclaimed block with nothing
/// released). The original runs under `own_clock`, because its precise variants reach the exported QPC on
/// 32-bit Windows (R5-F5).
///
/// # Safety
/// `lp` is the caller's out pointer, null or writable, as the API itself requires.
unsafe fn interrupt_time_or(lp: *mut u64, clock: fn() -> i64, with_sleep: bool, original: &OnceLock<InterruptFn>) { unsafe {
    let real = || {
        if let Some(o) = original.get() {
            own_clock(|| o(lp));
        }
    };
    // A session with `--scale-qpc` and without the duration axis hooks the two precise ones only to keep
    // them REAL (R5-F5, `install`): the session did not ask for this axis to move.
    if lp.is_null() || !SCALE_DUR.load(Ordering::Relaxed) {
        return real();
    }
    let released = || RELEASED.get().map(|r| r.quit_at(clock()));
    let fake = if detached() {
        released()
    } else {
        match ctl_ptr() {
            Some(p) => {
                let (dur, now) = read_dur_with(p as *const Ctl, clock);
                let value = dur.quit_at(now, RELEASE_AT_QUIT.load(Ordering::Acquire));
                // Ownership checked after the read (R2-S6), as every duration detour does.
                if still_ours(p as *const Ctl) { Some(value) } else { released() }
            }
            None => None,
        }
    };
    match fake {
        Some(v) => {
            let v = if with_sleep { v.saturating_add(sleep_bias_now()) } else { v };
            core::ptr::write_unaligned(lp, v as u64);
        }
        None => real(),
    }
}}

pub(crate) unsafe extern "system" fn h_qit(lp: *mut u64) { unsafe {
    bump(IDX_QIT);
    interrupt_time_or(lp, real_quit, true, &O_QIT)
}}

pub(crate) unsafe extern "system" fn h_qitp(lp: *mut u64) { unsafe {
    bump(IDX_QITP);
    interrupt_time_or(lp, real_quitp, true, &O_QITP)
}}

pub(crate) unsafe extern "system" fn h_quitp(lp: *mut u64) { unsafe {
    bump(IDX_QUITP);
    interrupt_time_or(lp, real_quitp, false, &O_QUITP)
}}

// QPC axis (ADR-2 reversal, opt-in `scale_qpc`): scale QueryPerformanceCounter, so a target whose elapsed
// clock is monotonic/perf_counter (Python 3.13+), Stopwatch (.NET) or nanoTime (Java) - all QPC-backed -
// also accelerates. The anchor lives in the shared Ctl (dur_qpc_c0 / dur_qpc_q0), initialized by the core
// in prepare and REBASED on every set_multiplier (freeze then re-anchor), so a speed change never rewinds
// the axis (H-1, untouchable rule 3). Each call reads the base AND the multiplier in one read_qpc snapshot
// (they can never tear apart) and projects off the trampoline QPC. QueryPerformanceFrequency is left real,
// so elapsed (delta / freq) scales by exactly M. Spike A (2026-09-02) proved this is stable on Win11 today
// (E4's QPC hang did not recur with the bounded seqlock reader H-2).

/// The counter this process reads and the real one it stands for, taken at one instant. `None` where the
/// process reads the real one: there is no control block, or the session ended and nothing could be released.
///
/// # Safety
/// `o` must be the trampoline of `QueryPerformanceCounter`.
#[inline]
unsafe fn counter_and_real(o: QpcFn) -> Option<(i64, i64)> { unsafe {
    let ctl = ctl_ptr()? as *const Ctl;
    if !detached() {
        // The real counter inside the anchor's window, like every other reader (R4-S3). What a seqlock
        // reader needs is its clock read before the second look at `seq`, and the fence after it keeps
        // the time-stamp read from running past that look. Until R4/10a the counter came before the
        // anchor, which is as good on that count - but a speed-up that landed between the two paired
        // an early counter with the faster anchor, and with no floor under the elapsed time (R4-N4)
        // the answer fell below the anchor's base. Measured: 1 627 steps back in 20 s of rate changes
        // on x64, up to 0.18 s each. The floor and a rate change that reads its instant inside its
        // own write (F3) are what closed it - a mutation back to the old order stays clean.
        let clock = || {
            let mut real: i64 = 0;
            o(&mut real); // real QPC via the trampoline (bypasses this hook, no recursion)
            clock_fence();
            real
        };
        let (qpc, real) = read_qpc_with(ctl, clock);
        let fake = qpc.at(real, RELEASE_AT_QPC.load(Ordering::Acquire));
        // A block reclaimed mid-read (R2-S6) is not this session's, and the axis goes on as below.
        if still_ours(ctl) {
            return Some((fake, real));
        }
    }
    // The core is gone: on from where the axis stood, never back to the real counter (rule 3).
    let released = RELEASED.get()?;
    let mut real: i64 = 0;
    o(&mut real);
    Some((released.qpc_at(real), real))
}}

/// Whether `h_qpc` answers this thread with the real counter as it is. A call of the hook's own into a system
/// clock reaches that export from inside the system (R5-F5), and scaled it corrupts the clock the hook was
/// reading. A thread without thread-local storage cannot say whose call it is, and gets the same untouched
/// answer: a counter left real there is safer than a hook clock scaled under itself.
#[inline]
fn thread_reads_real_counter() -> bool {
    read_flag(&OWN_CLOCK).unwrap_or(true)
}

pub(crate) unsafe extern "system" fn h_qpc(lp: *mut i64) -> i32 { unsafe {
    // Counted like every other channel (R2-S3). QPC is the hottest clock a process calls, so the cost
    // was measured rather than assumed - and measured as an INTERLEAVED A/B on two hook builds, because
    // sequential batches drifted by ~9 ns between them and would have shown a slowdown that was not
    // there. Five alternating pairs, 5 M calls each, x64, probe `pqpc`: the counted build ran
    // +0.08 ns/call on average (worst pair +0.2), against ~25 ns for a bare QPC and ~37 ns hooked. The
    // bump disappears next to the trampoline call and the seqlock read it rides on - on one thread. Many
    // threads writing one counter is another matter (R5-WY11), hence its ceiling (`chrono_ctl::CALLS_CAP`).
    let o = match O_QPC.get() {
        Some(o) => *o,
        None => return 0,
    };
    // Not counted: a call of the hook's own is not the application's. A call without storage is not counted
    // as one either (`enter_detour`), because there the hook's own reads would count too, and the report
    // would name a gap the hook made itself.
    if thread_reads_real_counter() {
        return o(lp);
    }
    bump(IDX_QPC);
    if lp.is_null() {
        return o(lp);
    }
    match counter_and_real(o) {
        Some((counter, _)) => {
            core::ptr::write_unaligned(lp, counter);
            1
        }
        None => o(lp),
    }
}}

/// `IDXGISwapChain::GetFrameStatistics` (ADR-34): when the display last showed a frame, on the counter the
/// calling thread reads.
pub(crate) unsafe extern "system" fn h_frame_stats(swap_chain: *mut c_void, stats: *mut FrameStatistics) -> i32 { unsafe {
    let Some(o) = O_FRAME_STATS.get() else {
        return DXGI_ERROR_INVALID_CALL;
    };
    let answer = o(swap_chain, stats);
    bump(IDX_GFS);
    put_stamp_on_counter(answer, stats, || {
        O_QPC.get().filter(|_| !thread_reads_real_counter()).and_then(|qpc| counter_and_real(*qpc))
    });
    answer
}}

/// Put the stamp of one `answer` on the counter `clocks` reads, the session's and the real one at one instant.
/// A failed answer stays as it came, and so does a stamp where the counter is the real one: the thread gets it
/// untouched, or the session let the process go.
///
/// `clocks` is asked after DXGI has answered, so a stamp it took during the call lies behind this now and not
/// ahead of it.
///
/// # Safety
/// `stats` must be null or what the caller passed to `GetFrameStatistics`.
unsafe fn put_stamp_on_counter(answer: i32, stats: *mut FrameStatistics, clocks: impl FnOnce() -> Option<(i64, i64)>) { unsafe {
    if answer < 0 || stats.is_null() {
        return;
    }
    if let Some((counter, real)) = clocks() {
        let stamp = core::ptr::addr_of_mut!((*stats).sync_qpc_time);
        core::ptr::write_unaligned(stamp, stamp_on_counter(counter, real, core::ptr::read_unaligned(stamp)));
    }
}}

/// What a frame time stamp asked for before its trampoline is set answers, which no path reaches.
const DXGI_ERROR_INVALID_CALL: i32 = 0x887A_0001_u32 as i32;

// timeGetTime (winmm, duration axis, partial ADR-2 reversal of 2026-09-07): the SAME scaled millisecond
// count as GetTickCount, from the same QUIT and offset on purpose. Both exports answer "milliseconds since
// the system started", so a target reading one against the other has to see them agree - they differ by
// less than one tick in reality, and inventing that difference would need a second anchor for no gain.
// Wraps at 2^32 ms like the real one, and sooner under acceleration, which is the honest behaviour of a
// fast 32-bit counter.
//
// Once the core has gone it carries on from where the shared axis stood, at rate 1 - the same shape as
// h_tick32, so the two still agree after the session. Handing back the real value there rewound it by
// the whole acceleration (rule 3, measured 2026-09-24). The real value only when nothing could be
// released. The None arm is unreachable (make_hook fills the slot before any hook is enabled) and
// returns the real value rather than inventing a reading.
pub(crate) unsafe extern "system" fn h_timegettime() -> u32 { unsafe {
    let real = || O_TIMEGETTIME.get().map(|o| o()).unwrap_or(0);
    let after = || released_tick().map(|t| t as u32).unwrap_or_else(real);
    bump(IDX_TIMEGETTIME);
    if detached() {
        return after();
    }
    match ctl_ptr() {
        Some(p) => {
            let (dur, real_now, released_at) = dur_now(p as *const Ctl);
            let fake = dur.tick_at(real_now, released_at) as u32;
            // Ownership checked after the read (R2-S6), exactly as the tick detours do.
            if still_ours(p as *const Ctl) { fake } else { after() }
        }
        None => real(),
    }
}}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flags::set_flag;
    use crate::flags::tests::swap_tls_vector;

    /// The one field a session answers for is rewritten, and only in an answer that has it. A stamp left as it
    /// came is what kept Unity games at their own speed (ADR-34).
    #[test]
    fn the_stamp_of_an_answer_goes_on_the_counter_and_nothing_else_moves() {
        const REAL: i64 = 990;
        let after = |answer, clocks| {
            let mut stats =
                FrameStatistics { present_count: 1, present_refresh_count: 2, sync_refresh_count: 3, sync_qpc_time: REAL, sync_gpu_time: 5 };
            // SAFETY: a structure of the test's own.
            unsafe { put_stamp_on_counter(answer, &mut stats, || clocks) };
            assert_eq!((stats.present_count, stats.present_refresh_count), (1, 2));
            assert_eq!((stats.sync_refresh_count, stats.sync_gpu_time), (3, 5));
            stats.sync_qpc_time
        };
        let clocks = Some((50_000, 1_000));
        assert_eq!(after(0, clocks), 49_990, "ten ticks old on the session's counter as well");
        assert_eq!(after(DXGI_ERROR_INVALID_CALL, clocks), REAL, "a failed answer goes back as it came");
        assert_eq!(after(0, None), REAL, "a counter left real keeps its stamps real");
        // SAFETY: null is the case under test.
        unsafe { put_stamp_on_counter(0, core::ptr::null_mut(), || unreachable!("there is no stamp to put anywhere")) };
    }

    /// The counter and the stamp are answered alike on one thread, so both ask this one question.
    #[test]
    fn a_thread_that_cannot_say_whose_call_it_is_reads_the_real_counter() {
        assert!(!thread_reads_real_counter(), "a call of the application");
        let own = set_flag(&OWN_CLOCK, true);
        assert!(thread_reads_real_counter(), "a call of the hook's own");
        drop(own);
        let gone = swap_tls_vector(core::ptr::null());
        let without_storage = thread_reads_real_counter();
        swap_tls_vector(gone);
        assert!(without_storage, "a thread without thread-local storage");
        assert!(!thread_reads_real_counter(), "with the storage back it is the application's again");
    }
}
