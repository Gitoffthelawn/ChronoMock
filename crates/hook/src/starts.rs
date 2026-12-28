//! The programs this process is starting, and its own exit, which waits for them (ADR-39).
//!
//! Bringing a child into the session takes the call that starts it some tens of milliseconds, with the
//! child held for that time: suspended at first, then at its park (ADR-25). Windows ends every other
//! thread of a process that exits, so an exit on one thread while another is inside that call would leave
//! the child held for good: a program that never runs and never ends. Measured 2026-12-28 with a WebView2
//! application whose browser hands its work to the browser already running and ends at once: its crash
//! reporter stayed suspended after five sessions out of five, and after none of five runs without one.
//!
//! So the exit waits until the starts under way are done, and the child runs on the session clock like any
//! other. A start another thread begins meanwhile stands instead of adding to them - its thread is about to
//! be ended, as Windows would have ended it. Without a start under way the exit costs one atomic read.
//!
//! An end that does not pass through here (`TerminateProcess`, from this process or another) is not held
//! up. A child already at its park then goes on by itself, because the park is a mutex this process's
//! thread owns (`load::ChildPark`).

use std::sync::atomic::{AtomicU32, Ordering};

use chrono_ctl::inject::INJECT_TIMEOUT_MS;
use windows::Win32::System::Threading::{GetCurrentProcess, GetCurrentThreadId, TerminateProcess};

use crate::clock::real_quit;
use crate::load::ms_since;
use crate::log;
use crate::originals::O_EXIT;
use crate::waits::wait_raw;

/// How often the exit looks whether the starts are done.
const LOOK_EVERY_MS: u32 = 1;

/// The starts of one process and the thread that ends it.
struct Starts {
    under_way: AtomicU32,
    /// The thread the process exits on, 0 while it does not.
    exiting_on: AtomicU32,
}

static STARTS: Starts = Starts::new();

impl Starts {
    const fn new() -> Self {
        Starts { under_way: AtomicU32::new(0), exiting_on: AtomicU32::new(0) }
    }

    /// Count a start on `thread`, unless the process is exiting on another one. Counted first and asked
    /// second, where the exit says it is under way first and counts second: whichever order the two threads
    /// run in, one of them sees the other.
    fn begin(&self, thread: u32) -> bool {
        self.under_way.fetch_add(1, Ordering::SeqCst);
        let exiting_on = self.exiting_on.load(Ordering::SeqCst);
        if exiting_on == 0 || exiting_on == thread {
            return true;
        }
        self.end();
        false
    }

    fn end(&self) {
        self.under_way.fetch_sub(1, Ordering::SeqCst);
    }

    /// Say the process exits on `thread`, then look until no start is under way or `look` answers that the
    /// time is up. True when none is left.
    fn exit_on(&self, thread: u32, mut look: impl FnMut() -> bool) -> bool {
        self.exiting_on.store(thread, Ordering::SeqCst);
        while self.under_way.load(Ordering::SeqCst) != 0 {
            if !look() {
                return false;
            }
        }
        true
    }
}

/// A start this process has under way, from before the child is created until it is let go.
pub(crate) struct StartUnderWay;

impl StartUnderWay {
    /// Begin a start. On a process that is exiting it stands until the exit ends this thread, and for no
    /// longer than the exit itself may wait.
    pub(crate) fn begin() -> Self {
        // SAFETY: a query about this thread, no arguments.
        let thread = unsafe { GetCurrentThreadId() };
        if !STARTS.begin(thread) {
            // SAFETY: this process's own pseudo-handle, never signalled while a thread of it runs.
            unsafe { wait_raw(GetCurrentProcess(), INJECT_TIMEOUT_MS) };
            STARTS.under_way.fetch_add(1, Ordering::SeqCst);
        }
        StartUnderWay
    }
}

impl Drop for StartUnderWay {
    fn drop(&mut self) {
        STARTS.end();
    }
}

/// `RtlExitUserProcess`, which `ExitProcess` is: every orderly end of a process passes here, on the thread
/// that asked for it and before Windows ends the others. The wait is limited by the time a start and its
/// load may take, so a start that hangs holds the exit no longer than it holds its own caller.
pub(crate) unsafe extern "system" fn h_exit(status: u32) -> ! { unsafe {
    let began = real_quit();
    let done = STARTS.exit_on(GetCurrentThreadId(), || {
        wait_raw(GetCurrentProcess(), LOOK_EVERY_MS);
        ms_since(began) < u64::from(INJECT_TIMEOUT_MS)
    });
    if !done {
        log("[chrono_hook] the process exits with the start of another program not done - that program may stay suspended");
    }
    if let Some(o) = O_EXIT.get() {
        o(status);
    }
    // Not reached: the slot is filled before the detour is live. An exit that returned would run code
    // the compiler left out.
    let _ = TerminateProcess(GetCurrentProcess(), status);
    std::process::abort()
}}

#[cfg(test)]
mod tests {
    use super::*;

    const EXIT: u32 = 7;
    const OTHER: u32 = 8;

    /// The exit looks again while a start is under way and goes on when it is done, and it goes on with one
    /// that is not done when its time is up, saying which of the two it was.
    #[test]
    fn an_exit_waits_for_the_starts_under_way_and_no_longer_than_its_time() {
        let starts = Starts::new();
        assert!(starts.exit_on(EXIT, || panic!("nothing is under way, so there is nothing to look for")));

        let starts = Starts::new();
        assert!(starts.begin(OTHER));
        assert!(starts.begin(OTHER + 1));
        let mut looks = 0;
        assert!(starts.exit_on(EXIT, || {
            looks += 1;
            if looks > 1 {
                starts.end();
            }
            true
        }));
        assert_eq!(looks, 3, "one look with both under way, one after which the first is done, one for the second");

        let starts = Starts::new();
        assert!(starts.begin(OTHER));
        assert!(!starts.exit_on(EXIT, || false), "the time is up with a start under way");
    }

    /// A start begun while the process exits is not counted, or a process that starts programs all the time
    /// would never end. The thread the process exits on may still start one, from a library's own clean-up.
    #[test]
    fn a_start_begun_during_the_exit_is_not_waited_for() {
        let starts = Starts::new();
        assert!(starts.exit_on(EXIT, || true));
        assert!(!starts.begin(OTHER), "another thread's start stands");
        assert_eq!(starts.under_way.load(Ordering::SeqCst), 0, "and it is not counted");
        assert!(starts.begin(EXIT), "the exiting thread's own start goes on");
    }
}
