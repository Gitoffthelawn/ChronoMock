//! This process's place in the session's shared memory: the control block, its coverage slot, and whether
//! the block still belongs to the session this process joined.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use chrono_ctl::{bump_calls, Cov, Ctl, JoinsAs, read_core_pid};

pub(crate) static CTL_PTR: OnceLock<usize> = OnceLock::new();
pub(crate) static COV_PTR: OnceLock<usize> = OnceLock::new();
/// The registry slot `COV_PTR` points into, which the exit mark checks still names this process.
pub(crate) static COV_SLOT: OnceLock<usize> = OnceLock::new();

/// The pid of the core that owned the control block when this process joined its session. Kept so
/// every anchor read can confirm the block is still that session's (R2-S6, `still_ours`).
pub(crate) static CORE_PID: OnceLock<u32> = OnceLock::new();
/// How this process joined its session, from the gate its hook passed (ADR-40). Unset until it has joined.
pub(crate) static JOINED_AS: OnceLock<JoinsAs> = OnceLock::new();
/// Raised by the watcher when the core vanishes, so that every detour goes back to real time.
pub(crate) static DETACHED: AtomicBool = AtomicBool::new(false);

pub(crate) fn ctl_ptr() -> Option<*mut Ctl> {
    CTL_PTR.get().map(|a| *a as *mut Ctl)
}

/// How this process joined its session: before its program ran, unless the gate said otherwise.
pub(crate) fn joined_as() -> JoinsAs {
    JOINED_AS.get().copied().unwrap_or_default()
}

fn cov_ptr() -> Option<*mut Cov> {
    COV_PTR.get().map(|a| *a as *mut Cov)
}

/// Whether the control block still belongs to the session this process joined - checked AFTER a
/// value has been read from it, and the read discarded if not (R2-S6).
///
/// The section has a fixed name, so a NEW core reclaims it: it zeroes the whole block and writes its
/// own anchor. The session mutex proves no other CORE is alive, but it says nothing about the
/// previous session's TARGET, which is still running here and has not necessarily noticed its own
/// core died - the watcher is woken by the OS, but a thread wakeup is not instantaneous, and
/// this process may be suspended or preempted mid-read. In that window the target read a zeroed
/// block (1601, frozen) and then ANOTHER application's anchor: the one path where a target is handed
/// somebody else's time (rule 2).
///
/// Checking after the read is what makes it sound. The reclaiming core writes the pid LAST, so the
/// block only ever carries our pid while its anchor is still ours: seeing our pid after reading the
/// anchor means no reclaim happened in between, and seeing anything else - zero, or a new core's pid
/// - means the value we just read may not be ours, so we drop it and detach for good.
///
/// 🔴 Two measurements, both worth keeping next to the code. The leak is NOT reproducible on today's
/// design: 0 of 6 runs with this guard removed, killing the core hard and starting a new session at
/// year 3000 while the orphan sampled every 20 ms - because a second core REFUSES rather than waits
/// (`session.already_active`), so it cannot already be inside the window when the first one dies, and
/// starting a process takes far longer than the watcher takes to wake. And the guard is free: an
/// interleaved A/B on two hook builds over the QPC path (5 pairs, 3 M calls) came out at -0.06 ns per
/// call, inside the ±5 ns the probe's timer can even resolve. Unreachable today, free, and the only
/// path on which a target could be handed another session's clock - so it stays.
///
/// The pid alone is enough HERE, though joining asks for the core's creation time as well (R4-W2).
/// A pid is recycled only once no handle to its process is left, and this process holds one to its core
/// for as long as it lives (`CORE_HANDLE`, opened when it joined, never closed) - so no new core can ever
/// appear under our core's number while we watch. The creation time matters where no handle is held
/// yet, in `install`. Comparing it here as well was measured to cost about 0.8 ns on every clock read
/// (tools/probes/r4-6/hotpath.ps1, pairs against main) for a case that cannot happen.
pub(crate) fn still_ours(p: *const Ctl) -> bool {
    let Some(&mine) = CORE_PID.get() else {
        return true; // no owner was ever recorded (pre-session install): behave as before
    };
    if unsafe { read_core_pid(p) } == mine {
        return true;
    }
    // One-way, like the watcher's flag: a block that stopped being ours never becomes ours again.
    DETACHED.store(true, Ordering::SeqCst);
    false
}

/// This process's coverage slot, while the session it joined still holds it (R4-W2).
///
/// After the core is gone the slot is nobody's evidence any more - and once a new core has reclaimed the
/// block, the same slot belongs to the NEXT session, whose report would count this application's calls
/// as its own target's (read from the code before the fix, `tools/probes/r4-6`). The flag alone left
/// that window open until the watcher woke, and for good in a process whose watcher never started: a
/// detour that only counts - a connection, an observed wait, a direct process creation - never calls
/// `detached()`. So every write asks the block as well, the same pid comparison each clock read already
/// makes after its read.
///
/// No measurement reached that window - a probe that kept waiting or connecting through the next
/// session added nothing to it, with or without this check - and the check's cost could not be told
/// from nothing: `tools/probes/r4-6/hotpath.ps1` puts two copies of the same build 0.40 ns apart (ten
/// pairs of 200 million), and this check 0.45 ns from the same build without it. Unreachable in
/// measurement, and free as far as it can be measured, like the check after each read (R2-S6).
///
/// The end mark is not asked here: the core reads every slot's final counts BEFORE it marks the end, so
/// a count written after the mark lands in a slot nobody reads again, until a reclaim zeroes it - and
/// after a reclaim the pid no longer matches.
pub(crate) fn live_cov() -> Option<*mut Cov> {
    if DETACHED.load(Ordering::Relaxed) {
        return None;
    }
    let c = cov_ptr()?;
    still_ours(ctl_ptr()? as *const Ctl).then_some(c)
}

pub(crate) fn bump(idx: usize) {
    if let Some(p) = live_cov() {
        unsafe { bump_calls(p, idx) }
    }
}
