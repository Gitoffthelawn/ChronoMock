//! Setting the application's timers again when the session jumps or changes speed (ADR-36).
//!
//! Windows holds a timer as a real delay, worked out from the session's clock when the timer was set. So the
//! detours remember every timer they set (`table`), and when the clock changes the watcher works each delay
//! out again (`chrono_ctl::armed`) and gives it to Windows anew. A timer the watcher cannot set is counted,
//! and the audit names it (`timer.left_behind`).

use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use chrono_ctl::armed::{Armed, Clocks, Due, Plan};
use chrono_ctl::{
    add_timers_left_behind, scale_timer_elapse, scale_timer_period, scale_timer_period_ms, timer_elapse_hit_floor,
    timer_period_hit_floor, USER_TIMER_MINIMUM_MS,
};
use windows::core::s;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_INVALID_WINDOW_HANDLE, GetLastError, HANDLE, HMODULE,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetProcessMitigationPolicy, OpenThread, ProcessStrictHandleCheckPolicy,
    THREAD_QUERY_LIMITED_INFORMATION,
};

use crate::block::live_cov;
use crate::clock::{i64_to_ft, real_quit, SCALE_DUR};
use crate::originals::{
    IsWindowFn, NtQueryTimerFn, O_KILLTIMER, O_SETCTIMER, O_SETTIMER, O_SWT, O_SWTEX, O_TPGROUP, O_TPRELEASE,
    O_TPTIMEREX, ShutdownInProgressFn,
};
use crate::table::{Entry, Held, How, Key, Table};
use crate::timers::note_timer_at_floor;

static TIMERS: Table = Table::new();

/// Timers set since the last change that could not be remembered, so nothing will set them again.
static FORGOTTEN: AtomicU64 = AtomicU64::new(0);

/// Whether the hook sees a window timer being killed. Without that, one the application has killed would
/// come back to life at the next change.
static KILLS_SEEN: AtomicBool = AtomicBool::new(false);

/// The cleanup groups of thread-pool objects being closed right now, 0 where there is none, and how many more
/// are than have a place here (`close_group`).
static CLOSING: [AtomicUsize; 8] = [const { AtomicUsize::new(0) }; 8];
static MORE_CLOSING: AtomicU32 = AtomicU32::new(0);

/// `NtQueryTimer` and `RtlDllShutdownInProgress`, looked up once in `install`.
static QUERY_TIMER: OnceLock<NtQueryTimerFn> = OnceLock::new();
static SHUTDOWN_IN_PROGRESS: OnceLock<ShutdownInProgressFn> = OnceLock::new();

/// `IsWindow`, looked up beside `KillTimer`.
static IS_WINDOW: OnceLock<IsWindowFn> = OnceLock::new();

/// 100 ns ticks in a millisecond.
const MS: i64 = 10_000;

/// A timer that fires once is remembered from this real delay on. A shorter one is over before anybody could
/// change the speed under it, and programs set them by the thousand.
const WORTH_FOLLOWING: i64 = 100 * MS;

/// What the table is to hold about a timer once the application has set it or put it out.
pub(crate) enum Remember {
    /// The call failed, so the timer is what it was.
    AsItWas,
    /// It is not set any more, or not for long enough to follow.
    Nothing,
    This(Armed, How),
}

/// Look up what `follow` asks ntdll.
///
/// # Safety
/// Called from `install` only, with the handle of ntdll.
pub(crate) unsafe fn find_questions(ntdll: HMODULE) { unsafe {
    // SAFETY: both exports have the signatures their types give them, and ntdll is never unloaded.
    if let Some(query) = GetProcAddress(ntdll, s!("NtQueryTimer")) {
        let _ = QUERY_TIMER.set(std::mem::transmute::<unsafe extern "system" fn() -> isize, NtQueryTimerFn>(query));
    }
    if let Some(ending) = GetProcAddress(ntdll, s!("RtlDllShutdownInProgress")) {
        let _ = SHUTDOWN_IN_PROGRESS
            .set(std::mem::transmute::<unsafe extern "system" fn() -> isize, ShutdownInProgressFn>(ending));
    }
}}

/// Look up what `follow` asks user32, once the program has loaded it.
///
/// # Safety
/// `user32` must be the live, pinned handle of user32, and no lock of the table may be held.
pub(crate) unsafe fn find_window_question(user32: HMODULE) { unsafe {
    // SAFETY: the export has the signature its type gives it.
    if let Some(is_window) = GetProcAddress(user32, s!("IsWindow")) {
        let _ = IS_WINDOW.set(std::mem::transmute::<unsafe extern "system" fn() -> isize, IsWindowFn>(is_window));
    }
}}

/// Whether this process is in its last moments, with every other thread ended already.
pub(crate) fn process_is_ending() -> bool {
    // SAFETY: reads one flag of the loader and takes no argument.
    SHUTDOWN_IN_PROGRESS.get().is_some_and(|ending| unsafe { ending() } != 0)
}

/// The detour on `KillTimer` is live, and has been for as long as the ones that set window timers.
pub(crate) fn kills_are_seen() {
    KILLS_SEEN.store(true, Ordering::Release);
}

/// Set a timer or put it out through `call`, which reads the session's clock, makes the application's call and
/// says what to remember. The table is held around it, so the watcher comes either before the clock is read, or
/// after the timer is remembered. And what two threads of the application do to one timer is remembered in the
/// order they did it.
pub(crate) fn call_and_remember<R>(key: Key, call: impl FnOnce() -> (R, Remember)) -> R {
    let mut held = TIMERS.hold(key);
    let (answer, remember) = call();
    let followed = match (remember, &mut held) {
        (Remember::AsItWas, _) | (Remember::Nothing, None) => true,
        (Remember::Nothing, Some(held)) => {
            not_set(held, key);
            true
        }
        (Remember::This(armed, how), Some(held)) => remembered(held, key, armed, how),
        (Remember::This(..), None) => false,
    };
    if !followed {
        FORGOTTEN.fetch_add(1, Ordering::Relaxed);
    }
    answer
}

/// Put down that a timer is set. False when it cannot be followed.
///
/// A thread-pool timer the table does not hold is one the hook did not see created. Its cleanup group is not
/// known then, and neither is when its memory goes away, so it is not followed. One set while a group is
/// being closed is that group's, and about to end with it.
fn remembered(held: &mut Held, key: Key, armed: Armed, how: How) -> bool {
    let How::Pool { window_ms: asked, .. } = how else {
        let entry = Entry { key, armed: Some(armed), how };
        return held.put(entry, real_quit()) || {
            held.go_through(|old| is_there(old.key));
            held.put(entry, real_quit())
        };
    };
    let Some(entry) = held.get(key) else {
        return MORE_CLOSING.load(Ordering::SeqCst) != 0 || CLOSING.iter().any(|group| group.load(Ordering::SeqCst) != 0);
    };
    entry.armed = Some(armed);
    if let How::Pool { window_ms, .. } = &mut entry.how {
        *window_ms = asked;
    }
    true
}

/// Whether the window or the thread a window timer belongs to is still there. Such a timer ends with it, and
/// the hook does not hear of that. True for every other timer.
fn is_there(key: Key) -> bool {
    match key {
        // SAFETY: a question about a number, which may be of any window or of none.
        Key::Window { window, .. } => IS_WINDOW.get().is_none_or(|is_window| unsafe { is_window(window as *mut c_void) } != 0),
        Key::Thread { thread, .. } => thread_runs(thread),
        Key::Waitable { .. } | Key::Pool { .. } => true,
    }
}

/// Put down that a timer is not set, or no longer worth following.
fn not_set(held: &mut Held, key: Key) {
    match (key, held.get(key)) {
        (Key::Pool { .. }, Some(entry)) => entry.armed = None,
        (_, Some(_)) => held.take(key),
        (_, None) => {}
    }
}

/// The application is about to close the thread-pool timer of `key`: from here on it is not set again. Waits for
/// the watcher when it is setting that very timer, whose memory goes away with the call that follows this one.
/// Nobody else may be setting it, because the pool allows no use of a timer that is being closed.
pub(crate) fn forget(key: Key) {
    if TIMERS.nothing_near(key) {
        return;
    }
    if let Some(mut held) = TIMERS.hold(key) {
        held.take(key);
    }
}

/// What to remember of a timer set for `due` (100 ns, negative for a length of time).
///
/// Nothing when no change can make it owe something else: a length of time in a session that does not speed
/// timers up, and a timer that fires once and too soon for a change to come first.
fn worth(due: i64, period_ms: i64, how: How, now: &Clocks) -> Remember {
    let armed = Armed::new(due, period_ms, now);
    let moves = due >= 0 || SCALE_DUR.load(Ordering::Relaxed);
    if moves && (period_ms > 0 || armed.left(now.real) >= WORTH_FOLLOWING) {
        Remember::This(armed, how)
    } else {
        Remember::Nothing
    }
}

/// What to remember of a window timer the application has just set, `period_ms` as it asked.
pub(crate) fn window_timer(key: Key, procedure: usize, tolerance: Option<u32>, period_ms: u32, now: &Clocks) -> Remember {
    // Windows takes a period under its minimum for the minimum, and there is no window timer that fires once.
    let period_ms = i64::from(period_ms.max(USER_TIMER_MINIMUM_MS));
    let how = match key {
        Key::Thread { .. } => How::Thread,
        _ => How::Window { procedure, tolerance, settle_at: 0 },
    };
    worth(-period_ms * MS, period_ms, how, now)
}

/// What to remember of a kernel timer the application has just set, with `due` and `period_ms` as it asked.
pub(crate) fn waitable_timer(due: i64, period_ms: i32, how: How, now: &Clocks) -> Remember {
    worth(due, period_ms.into(), how, now)
}

/// What to remember of a thread-pool timer the application has just set.
pub(crate) fn pool_timer(due: i64, period_ms: u32, window_ms: u32, now: &Clocks) -> Remember {
    worth(due, period_ms.into(), How::Pool { window_ms, group: 0 }, now)
}

/// A thread-pool timer was created in `group`, 0 for none. Remembered from now on, because the memory of such
/// a timer is the pool's and is freed the moment it is closed: only a timer whose whole life the hook has
/// seen is ever touched. Without room it is not remembered, and so never set again.
pub(crate) fn pool_timer_created(timer: usize, group: usize) {
    let every_end_is_seen = O_TPRELEASE.get().is_some() && O_TPGROUP.get().is_some();
    let key = Key::Pool { timer };
    if let Some(mut held) = every_end_is_seen.then(|| TIMERS.hold(key)).flatten() {
        let _ = held.put(Entry { key, armed: None, how: How::Pool { window_ms: 0, group } }, real_quit());
    }
}

/// Close the cleanup group `group` through `close`. Its timers end with it, and nothing says which they were,
/// so they are forgotten first. And again after it, because a callback still running may have created one more
/// in the meantime, which the watcher leaves alone for as long as its group is being closed (`pool_again`).
pub(crate) fn close_group<R>(group: usize, close: impl FnOnce() -> R) -> R {
    let place = CLOSING.iter().find(|place| place.compare_exchange(0, group, Ordering::SeqCst, Ordering::Relaxed).is_ok());
    if place.is_none() {
        MORE_CLOSING.fetch_add(1, Ordering::SeqCst);
    }
    forget_group(group);
    let answer = close();
    forget_group(group);
    match place {
        Some(place) => place.store(0, Ordering::SeqCst),
        None => {
            MORE_CLOSING.fetch_sub(1, Ordering::SeqCst);
        }
    }
    answer
}

fn forget_group(closed: usize) {
    for mut held in TIMERS.each() {
        held.go_through(|entry| !matches!(entry.how, How::Pool { group, .. } if group == closed));
    }
}

/// What became of one timer at a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum After {
    /// It stands where it should, set again or not.
    Right,
    /// It goes on as it was set, and should not.
    Behind,
    /// It is over, or the application has let it go in a way nobody told the hook.
    Gone,
}

/// One look at the timers.
#[derive(Clone, Copy)]
struct Look {
    now: Clocks,
    /// Nobody will come back to them.
    last: bool,
    /// Whether a handle that is no longer open ends the process instead of failing the call.
    strict_handles: bool,
}

/// Set every timer again that a change of the session's clock has moved, on the clock `clock` reads, and count
/// the ones that could not be. Run by the watcher alone.
pub(crate) fn set_again(clock: impl Fn() -> Option<Clocks>) {
    let mut behind = FORGOTTEN.swap(0, Ordering::Relaxed);
    if !TIMERS.is_empty() {
        become_a_window_thread();
        let strict_handles = strict_handles();
        for mut held in TIMERS.each() {
            // Read for each shard, so a timer set while the ones before it were looked at is not taken for old.
            let Some(now) = clock() else { break };
            held.set_each(|entry| {
                let after = again(entry, &Look { now, last: false, strict_handles });
                behind += u64::from(after == After::Behind);
                stays(entry, after)
            });
        }
        // What the table holds is not touched any more once it is given up, so whatever runs stayed behind.
        behind += u64::from(TIMERS.given_up());
    }
    note_left_behind(behind);
}

/// Count timers a change did not reach, for the audit.
fn note_left_behind(timers: u64) {
    if timers != 0
        && let Some(cov) = live_cov()
    {
        // SAFETY: `live_cov` answers this process's own slot in the session's block, which stays mapped.
        unsafe { add_timers_left_behind(cov, timers) }
    }
}

/// Whether an entry stays in the table. A thread-pool timer that is over does, no longer set.
fn stays(entry: &mut Entry, after: After) -> bool {
    if after != After::Gone {
        return true;
    }
    entry.armed = None;
    matches!(entry.key, Key::Pool { .. })
}

/// The session lets the program go: every timer is set for the real time that was left to it, one last time,
/// and forgotten. A window timer starts its period over instead, as nobody stays to take its second step
/// (`window_again`). Run by the watcher, once the detours remember nothing more.
pub(crate) fn let_timers_go(clock: impl Fn() -> Option<Clocks>) {
    become_a_window_thread();
    let strict_handles = strict_handles();
    for mut held in TIMERS.each() {
        let now = clock();
        held.set_each(|entry| {
            if let Some(now) = now {
                let _ = again(entry, &Look { now, last: true, strict_handles });
            }
            false
        });
    }
}

/// Work one timer's delay out again and set it when it has moved.
fn again(entry: &mut Entry, look: &Look) -> After {
    let Some(armed) = entry.armed else { return After::Right };
    match (entry.key, entry.how) {
        (Key::Window { window, id }, How::Window { procedure, tolerance, .. }) => {
            window_again(entry, armed, WindowTimer { window, id, procedure, tolerance }, look)
        }
        (Key::Thread { thread, .. }, _) => match armed.plan(&look.now) {
            Plan::Keep => After::Right,
            _ if thread_runs(thread) => After::Behind,
            _ => After::Gone,
        },
        (Key::Waitable { handle }, _) => waitable_again(entry, armed, HANDLE(handle as *mut c_void), look),
        (Key::Pool { timer }, _) => pool_again(entry, armed, timer as *mut c_void, look),
        // A window timer is never remembered any other way (`window_timer`).
        (Key::Window { .. }, _) => After::Gone,
    }
}

/// Whether a thread under that number runs. A window timer without a window ends with its thread.
fn thread_runs(thread: u32) -> bool {
    // SAFETY: a question about a thread, and the handle is closed at once.
    unsafe {
        OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, thread).is_ok_and(|handle| {
            let _ = CloseHandle(handle);
            true
        })
    }
}

/// A window timer as Windows is given it.
#[derive(Clone, Copy)]
struct WindowTimer {
    window: usize,
    id: usize,
    procedure: usize,
    tolerance: Option<u32>,
}

impl WindowTimer {
    /// Give the timer to Windows with this period, in real 100 ns.
    fn set(&self, period: i64, m: i64) -> After {
        let ms = u32::try_from((period + MS - 1) / MS).unwrap_or(u32::MAX);
        let (window, procedure) = (self.window as *mut c_void, self.procedure as *const c_void);
        // SAFETY: the original of the call the application set this very timer with, with what it gave.
        let answer = unsafe {
            match self.tolerance {
                None => O_SETTIMER.get().map(|set| set(window, self.id, ms, procedure)),
                Some(tolerance) => {
                    O_SETCTIMER.get().map(|set| set(window, self.id, ms, procedure, scaled_tolerance(tolerance, m)))
                }
            }
        };
        match answer {
            Some(0) if unsafe { GetLastError() } == ERROR_INVALID_WINDOW_HANDLE => After::Gone,
            None | Some(0) => After::Behind,
            Some(_) => After::Right,
        }
    }
}

/// `TIMERV_NO_COALESCING` (winuser.h), which is no length of time, as 0, the system's own choice, is none.
const NO_COALESCING: u32 = u32::MAX;

/// The tolerance of `SetCoalescableTimer` divided by the speed, never to 0, which would mean another thing.
pub(crate) fn scaled_tolerance(tolerance: u32, m: i64) -> u32 {
    if tolerance == 0 || tolerance == NO_COALESCING {
        return tolerance;
    }
    scale_timer_elapse(tolerance, m).max(1)
}

/// A window timer whose time left is this close to its whole period is simply given the period: the
/// difference is under what a person sees, and the second step below is saved.
const ONE_STEP: i64 = 200 * MS;

/// The shortest first time of the two steps, so the second one comes between two firings and not after them.
const SHORTEST_FIRST: i64 = 50 * MS;

/// How long after the first firing the period is put back, at most.
const SETTLE: i64 = 2_000 * MS;

/// A window timer has one number for its first time and for every one after, so a timer half-way through a
/// long period takes two steps: first the time it had left, and once that has fired, the period again
/// (`settle_windows`). The second step waits a little after the firing, because setting a timer takes a
/// firing away that still waits in the queue (measured 2026-12-24, `tools/probes/pmidway/ptick.c`). An
/// application that wanted one firing has killed the timer by then, and the second step never comes.
fn window_again(entry: &mut Entry, armed: Armed, timer: WindowTimer, look: &Look) -> After {
    let now = &look.now;
    let half_way = matches!(entry.how, How::Window { settle_at, .. } if settle_at != 0);
    let (left, moved) = match armed.plan(now) {
        Plan::Move { real_left, armed } => (real_left, armed),
        // Its first step may be under way with nobody left to make the second.
        _ if look.last && half_way => return settle_window(entry, armed, timer, now),
        _ => return After::Right,
    };
    if !KILLS_SEEN.load(Ordering::Acquire) {
        return After::Behind;
    }
    let period_ms = u32::try_from(armed.period_ms).unwrap_or(u32::MAX);
    if timer_elapse_hit_floor(period_ms, now.length_m) {
        note_timer_at_floor();
    }
    let period = i64::from(scale_timer_elapse(period_ms, now.length_m)) * MS;
    if look.last || period - left < ONE_STEP {
        return settle_window(entry, armed, timer, now);
    }
    let first = left.max(SHORTEST_FIRST);
    let after = timer.set(first, now.length_m);
    if after == After::Right {
        let real_due = now.real.saturating_add(first);
        entry.armed = Some(Armed { real_due, ..moved });
        put_settle_at(entry, real_due.saturating_add((first / 2).min(SETTLE)));
    }
    after
}

/// Give a window timer its whole period from now on.
fn settle_window(entry: &mut Entry, armed: Armed, timer: WindowTimer, now: &Clocks) -> After {
    let real_ms = scale_timer_elapse(u32::try_from(armed.period_ms).unwrap_or(u32::MAX), now.length_m);
    let after = timer.set(i64::from(real_ms) * MS, now.length_m);
    if after == After::Right {
        entry.armed = Some(Armed::new(-armed.period_ms.saturating_mul(MS), armed.period_ms, now));
        put_settle_at(entry, 0);
    }
    after
}

fn put_settle_at(entry: &mut Entry, real: i64) {
    if let How::Window { settle_at, .. } = &mut entry.how {
        *settle_at = real;
    }
}

/// Put the period back of every window timer whose first step has fired. Answers how long until the next one
/// is due, in real 100 ns, `None` when there is none.
pub(crate) fn settle_windows(clock: impl Fn() -> Option<Clocks>) -> Option<i64> {
    let mut next: Option<i64> = None;
    for mut held in TIMERS.each() {
        let now = clock()?;
        held.set_each(|entry| {
            let (Key::Window { window, id }, How::Window { procedure, tolerance, settle_at }) = (entry.key, entry.how) else {
                return true;
            };
            let Some(armed) = entry.armed.filter(|_| settle_at != 0) else { return true };
            let left = settle_at - now.real;
            if left > 0 {
                next = Some(next.map_or(left, |sooner| sooner.min(left)));
                return true;
            }
            let after = settle_window(entry, armed, WindowTimer { window, id, procedure, tolerance }, &now);
            if after == After::Behind {
                // Windows would not take it, so it goes on with its first time for a period.
                put_settle_at(entry, 0);
                note_left_behind(1);
            }
            after != After::Gone
        });
    }
    next
}

/// Whether using a handle that is no longer open ends this process: the policy that makes it so, or the
/// verifier a developer runs a program under. The hook does not hear of a kernel timer being closed, so in
/// such a process it does not touch one again.
fn strict_handles() -> bool {
    let mut policy = 0u32;
    // SAFETY: the policy is one word of flags, written into a local of that size, and the module is only asked for.
    unsafe {
        let asked = GetProcessMitigationPolicy(
            GetCurrentProcess(),
            ProcessStrictHandleCheckPolicy,
            (&raw mut policy).cast(),
            size_of::<u32>(),
        );
        // The first flag: `RaiseExceptionOnInvalidHandleReference` (winnt.h).
        (asked.is_ok() && policy & 1 != 0) || GetModuleHandleA(s!("verifier.dll")).is_ok()
    }
}

/// A kernel timer that does not run answers the time left to it as if it had been due when the machine
/// started, one that runs never less than a moment ago (measured 2026-12-24, `tools/probes/pmidway/prearm.c`).
const NOT_RUNNING: i64 = -1_000 * MS;

/// `STATUS_ACCESS_DENIED`: the handle is of a timer, and may only be used to set it.
const STATUS_ACCESS_DENIED: i32 = 0xC000_0022u32 as i32;

/// What Windows says of a kernel timer.
enum Timer {
    /// The time left to it (100 ns), and whether it stands signalled.
    Runs { left: i64, signalled: bool },
    /// It does not run, or the handle is no longer of a timer.
    Not,
    /// Windows would not say.
    Unknown,
}

fn timer_state(timer: HANDLE) -> Timer {
    /// `TIMER_BASIC_INFORMATION`.
    #[repr(C)]
    #[derive(Default)]
    struct Basic {
        remaining: i64,
        signalled: u8,
    }
    let Some(query) = QUERY_TIMER.get() else { return Timer::Unknown };
    let mut basic = Basic::default();
    // SAFETY: a question about a handle of this process, answered into a local of the size passed.
    let status = unsafe { query(timer, 0, (&raw mut basic).cast(), size_of::<Basic>() as u32, std::ptr::null_mut()) };
    match status {
        STATUS_ACCESS_DENIED => Timer::Unknown,
        failed if failed < 0 => Timer::Not,
        _ if basic.remaining < NOT_RUNNING => Timer::Not,
        _ => Timer::Runs { left: basic.remaining, signalled: basic.signalled != 0 },
    }
}

/// A kernel timer is asked first whether it still runs: the application can close it, cancel it through another
/// handle, or let another process set it, without the hook hearing of it. One with a completion routine is left
/// as it is, because the routine runs on the thread that set the timer, and that would now be the watcher.
fn waitable_again(entry: &mut Entry, armed: Armed, timer: HANDLE, look: &Look) -> After {
    let now = &look.now;
    let (mut left, mut moved) = match armed.plan(now) {
        Plan::Move { real_left, armed } => (real_left, armed),
        Plan::Keep => return After::Right,
        Plan::Over => return After::Gone,
    };
    if look.strict_handles {
        return After::Behind;
    }
    let periodic = armed.period_ms > 0;
    let signalled = match timer_state(timer) {
        Timer::Runs { left, signalled } if periodic || left > 0 => signalled,
        Timer::Runs { .. } | Timer::Not => return After::Gone,
        Timer::Unknown => return After::Behind,
    };
    let How::Waitable { routine: false, resume, tolerable } = entry.how else {
        return After::Behind;
    };
    if periodic && signalled {
        // It has fired and nobody has waited for it yet. Setting it takes that away, so it fires at once.
        left = 0;
        moved = Armed { due: Due::Session(now.session), real_due: now.real, ..moved };
    }
    let asked_ms = i32::try_from(armed.period_ms).unwrap_or(i32::MAX);
    if timer_period_hit_floor(asked_ms.into(), now.length_m) {
        note_timer_at_floor();
    }
    let (due, period) = (-left, scale_timer_period(asked_ms, now.length_m));
    let nothing = std::ptr::null();
    // SAFETY: the original of a call that takes a timer, a due to read, and no routine and no context.
    let set = unsafe {
        match (resume, O_SWT.get(), O_SWTEX.get()) {
            (false, _, Some(set)) => set(timer, &due, period, nothing, nothing, nothing, tolerable),
            (_, Some(set), _) => set(timer, &due, period, nothing, nothing, i32::from(resume)),
            _ => 0,
        }
    };
    if set == 0 {
        return After::Behind;
    }
    entry.armed = Some(moved);
    After::Right
}

/// A thread-pool timer is safe to set as long as it is in the table: closing it takes it out first, and waits
/// for the watcher when it is here (`forget`, `close_group`).
fn pool_again(entry: &mut Entry, armed: Armed, timer: *mut c_void, look: &Look) -> After {
    let now = &look.now;
    let (left, moved) = match armed.plan(now) {
        Plan::Move { real_left, armed } => (real_left, armed),
        Plan::Keep => return After::Right,
        Plan::Over => return After::Gone,
    };
    let How::Pool { window_ms, group } = entry.how else { return After::Gone };
    if group != 0 && CLOSING.iter().any(|closing| closing.load(Ordering::SeqCst) == group) {
        return After::Gone;
    }
    // One of the groups without a place may be this timer's, and then its memory may be gone.
    let sure_of_its_group = group == 0 || MORE_CLOSING.load(Ordering::SeqCst) == 0;
    let Some(set) = O_TPTIMEREX.get().filter(|_| sure_of_its_group) else {
        return After::Behind;
    };
    let asked_ms = u32::try_from(armed.period_ms).unwrap_or(u32::MAX);
    if timer_period_hit_floor(asked_ms.into(), now.length_m) {
        note_timer_at_floor();
    }
    let due = i64_to_ft(-left);
    let (period, window) = (scale_timer_period_ms(asked_ms, now.length_m), scale_timer_elapse(window_ms, now.length_m));
    // SAFETY: the timer is not closed while its entry is held, and the due is a local.
    let was_set = unsafe { set(timer, &due, period, window) };
    if was_set == 0 && asked_ms == 0 {
        // It fired its one time between the look at the clock and this call, so it is not to fire again.
        // SAFETY: as above. Without a due the timer is put out.
        unsafe { set(timer, std::ptr::null(), 0, 0) };
        return After::Gone;
    }
    entry.armed = Some(moved);
    After::Right
}

/// `IsGUIThread` as user32 exports it: whether this thread can use windows, making it one that can when asked.
type IsGuiThreadFn = unsafe extern "system" fn(i32) -> i32;

/// Have Windows get this thread ready for window calls before a lock of the table is held. The first such call
/// of a thread runs start-up code of user32, which may wait for the loader, and a thread that holds the
/// loader may be waiting for that lock. Only through the user32 the program has loaded itself.
fn become_a_window_thread() {
    if O_KILLTIMER.get().is_none() || TIMERS.is_empty() {
        return;
    }
    // SAFETY: the export has the signature winuser.h gives it, and user32 is pinned by the detour on it.
    unsafe {
        let ready = GetModuleHandleA(s!("user32.dll")).ok().and_then(|user32| GetProcAddress(user32, s!("IsGUIThread")));
        if let Some(ready) = ready {
            std::mem::transmute::<unsafe extern "system" fn() -> isize, IsGuiThreadFn>(ready)(1);
        }
    }
}

/// On the real functions of Windows, given to the slots the detours would fill. An entry is changed on its own,
/// not in the table, wherever that is enough: the table is one for the process, and so for every test.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::originals::O_NTCANCEL;
    use crate::timers::{h_ntcancel, h_tp_alloc, h_tp_group, h_tp_release};
    use windows::core::{w, PCSTR};
    use windows::Win32::Foundation::{DUPLICATE_HANDLE_OPTIONS, DuplicateHandle};
    use windows::Win32::System::Threading::{
        CancelWaitableTimer, CreateEventW, CreateThreadpoolCleanupGroup, CreateWaitableTimerW, TP_CALLBACK_ENVIRON_V3,
        TP_CALLBACK_PRIORITY_NORMAL, WaitForSingleObject,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HWND_MESSAGE, MSG, PeekMessageW, PM_REMOVE, WINDOW_EX_STYLE, WINDOW_STYLE,
    };

    const SECOND: i64 = 1_000 * MS;
    const PLAIN: How = How::Waitable { routine: false, resume: false, tolerable: 0 };
    /// The right to ask a timer how it stands, and nothing else (winnt.h).
    const TIMER_QUERY_STATE: u32 = 1;

    /// Give every slot this file calls through the function of Windows it stands for.
    fn real_functions() {
        fn fill<T: Copy>(slot: &OnceLock<T>, module: HMODULE, name: PCSTR) {
            // SAFETY: the slot's type is the signature of that export, and neither module is ever unloaded.
            let function = unsafe { GetProcAddress(module, name) }.expect("an export of Windows");
            assert_eq!(size_of::<T>(), size_of_val(&function));
            // SAFETY: as above, and the sizes are the same.
            let _ = slot.set(unsafe { std::mem::transmute_copy(&function) });
        }
        // SAFETY: this process has all three loaded, user32 by the imports of these tests.
        let [ntdll, kernel32, user32] =
            [s!("ntdll.dll"), s!("kernel32.dll"), s!("user32.dll")].map(|name| unsafe { GetModuleHandleA(name) }.expect("loaded"));
        fill(&O_SWT, kernel32, s!("SetWaitableTimer"));
        fill(&O_SWTEX, kernel32, s!("SetWaitableTimerEx"));
        fill(&O_SETTIMER, user32, s!("SetTimer"));
        fill(&O_SETCTIMER, user32, s!("SetCoalescableTimer"));
        fill(&O_NTCANCEL, ntdll, s!("NtCancelTimer"));
        fill(&crate::originals::O_TPALLOC, ntdll, s!("TpAllocTimer"));
        fill(&O_TPRELEASE, ntdll, s!("TpReleaseTimer"));
        fill(&O_TPGROUP, ntdll, s!("TpReleaseCleanupGroupMembers"));
        fill(&O_TPTIMEREX, ntdll, s!("TpSetTimerEx"));
        // SAFETY: the handle of ntdll.
        unsafe { find_questions(ntdll) };
    }

    /// The clocks of a session that has just changed to `speed`, after running at x1.
    fn at(real: i64, speed: i64) -> Clocks {
        Clocks { real, session: real, wall: real, wall_m: speed, length_m: speed }
    }

    fn look(now: Clocks) -> Look {
        Look { now, last: false, strict_handles: false }
    }

    /// A kernel timer set `ago` for `due` and every `period_s` after it, and its entry.
    fn kernel_timer(due: i64, period_s: i64, ago: i64, how: How) -> (HANDLE, Entry) {
        real_functions();
        let before = at(real_quit() - ago, 1);
        // SAFETY: a timer of this test, and a due that lives through the call.
        let timer = unsafe {
            let timer = CreateWaitableTimerW(None, false, None).expect("a timer");
            let set = O_SWT.get().expect("filled")(timer, &due, (period_s * 1_000) as i32, std::ptr::null(), std::ptr::null(), 0);
            assert_ne!(set, 0);
            timer
        };
        let key = Key::Waitable { handle: timer.0 as usize };
        (timer, Entry { key, armed: Some(Armed::new(due, period_s * 1_000, &before)), how })
    }

    fn left_of(timer: HANDLE) -> Option<i64> {
        match timer_state(timer) {
            Timer::Runs { left, .. } => Some(left),
            _ => None,
        }
    }

    /// A timer of a minute, 30 seconds in, has half a second left at x60, and goes on every second.
    #[test]
    fn a_running_kernel_timer_is_given_the_time_it_has_left() {
        let (timer, mut entry) = kernel_timer(-60 * SECOND, 60, 30 * SECOND, PLAIN);
        assert_eq!(again(&mut entry, &look(at(real_quit(), 60))), After::Right);
        let left = left_of(timer).expect("the timer runs");
        assert!((0..=SECOND / 2).contains(&left), "{left} left instead of half a second");
        // SAFETY: a wait on a timer of this test.
        let fired: Vec<bool> = (0..2).map(|_| unsafe { WaitForSingleObject(timer, 10_000) }.0 == 0).collect();
        assert_eq!(fired, [true, true], "it fires once more a second later, and not after a minute");
    }

    /// Nothing tells the hook that a timer was cancelled through another handle, or that its own handle is of
    /// something else by now. Setting such a timer again would wake a program that has given it up, so Windows is
    /// asked first.
    #[test]
    fn a_kernel_timer_the_application_gave_up_is_not_set_again() {
        let (timer, mut entry) = kernel_timer(-60 * SECOND, 60, 0, PLAIN);
        // SAFETY: the timer of this test.
        unsafe { CancelWaitableTimer(timer) }.expect("cancelled");
        assert_eq!(again(&mut entry, &look(at(real_quit(), 60))), After::Gone);
        assert_eq!(left_of(timer), None, "the cancelled timer runs again");

        // SAFETY: an event of this test.
        let event = unsafe { CreateEventW(None, true, false, None) }.expect("an event");
        entry.key = Key::Waitable { handle: event.0 as usize };
        assert_eq!(again(&mut entry, &look(at(real_quit(), 60))), After::Gone, "an event was taken for the timer");
    }

    /// A cancelled timer is forgotten, and one whose cancelling failed goes on running, so it is still followed.
    #[test]
    fn a_kernel_timer_is_forgotten_when_it_is_cancelled() {
        let (timer, entry) = kernel_timer(-60 * SECOND, 60, 0, PLAIN);
        // SAFETY: a second handle to the timer of this test, with the right to ask it and no other.
        let asked_only = unsafe {
            let (mut handle, me) = (HANDLE::default(), GetCurrentProcess());
            DuplicateHandle(me, timer, me, &raw mut handle, TIMER_QUERY_STATE, false, DUPLICATE_HANDLE_OPTIONS(0)).expect("duplicated");
            handle
        };
        for (handle, stays) in [(timer, false), (asked_only, true)] {
            let key = Key::Waitable { handle: handle.0 as usize };
            assert!(TIMERS.hold(key).expect("free").put(Entry { key, ..entry }, real_quit()));
            // SAFETY: cancels the timer of this test.
            let status = unsafe { h_ntcancel(handle, std::ptr::null_mut()) };
            assert_eq!((status < 0, TIMERS.hold(key).expect("free").get(key).is_some()), (stays, stays), "{status:#x}");
            TIMERS.hold(key).expect("free").take(key);
        }
        assert_eq!(left_of(timer), None, "it still runs");
    }

    /// A completion routine runs on the thread that set the timer, and a process that ends on a bad handle must
    /// never be given one: such a timer stays as it is, and is counted. Only when it should have moved at all.
    #[test]
    fn a_kernel_timer_that_must_not_be_set_again_is_counted() {
        let routine = How::Waitable { routine: true, resume: false, tolerable: 0 };
        for (how, strict_handles) in [(routine, false), (PLAIN, true)] {
            let (timer, mut entry) = kernel_timer(-60 * SECOND, 60, 0, how);
            let now = at(real_quit(), 60);
            assert_eq!(again(&mut entry, &Look { strict_handles, ..look(now) }), After::Behind);
            assert!(left_of(timer).expect("it runs") > 50 * SECOND, "the timer was set again");
            assert_eq!(again(&mut entry, &Look { strict_handles, ..look(at(now.real, 1)) }), After::Right);
        }
    }

    /// Setting a timer takes a firing away that nobody has waited for yet, so it fires at once instead.
    #[test]
    fn a_firing_nobody_has_waited_for_is_not_lost() {
        let (timer, mut entry) = kernel_timer(-1, 60, 0, PLAIN);
        while !matches!(timer_state(timer), Timer::Runs { signalled: true, .. }) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let later = real_quit() + 5 * SECOND;
        assert_eq!(again(&mut entry, &look(at(later, 60))), After::Right);
        // SAFETY: a wait on the timer of this test.
        assert_eq!(unsafe { WaitForSingleObject(timer, 500) }.0, 0, "the firing was taken away");
    }

    /// A window timer half-way through its period first gets the time it has left, then its period. One the
    /// hook could not see being killed is left alone, and one of a window that is gone is forgotten.
    #[test]
    fn a_window_timer_takes_two_steps() {
        real_functions();
        // SAFETY: a window of this thread that nobody sees.
        let window = unsafe {
            CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!(""), WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None)
        }
        .expect("a window");
        let key = Key::Window { window: window.0 as usize, id: 9 };
        let how = How::Window { procedure: 0, tolerance: None, settle_at: 0 };
        let set = real_quit() - 30 * SECOND;
        let fresh = Entry { key, armed: Some(Armed::new(-60 * SECOND, 60_000, &at(set, 1))), how };
        let settle_of = |entry: &Entry| match entry.how {
            How::Window { settle_at, .. } => settle_at,
            _ => unreachable!("the entry is of a window timer"),
        };

        let mut entry = fresh;
        assert_eq!(again(&mut entry, &look(at(real_quit(), 60))), After::Behind, "a kill of it would go unseen");
        kills_are_seen();
        let now = real_quit();
        assert_eq!(again(&mut entry, &look(at(now, 60))), After::Right);
        let settle_at = settle_of(&entry);
        assert!(settle_at > now + SECOND / 2, "the period is put back before the first firing");
        // The second step, at its time, through the table as the watcher takes it.
        assert!(TIMERS.hold(key).expect("free").put(entry, now));
        assert_eq!(settle_windows(|| Some(at(settle_at - 7, 60))), Some(7), "the watcher has to come back for it");
        assert_eq!(settle_windows(|| Some(at(settle_at, 60))), None);
        let settled = *TIMERS.hold(key).expect("free").get(key).expect("still there");
        assert_eq!((settle_of(&settled), settled.armed.expect("set").left(settle_at)), (0, SECOND));
        let mut message = MSG::default();
        let started = std::time::Instant::now();
        // SAFETY: takes the messages of this thread.
        while !unsafe { PeekMessageW(&raw mut message, None, 0, 0, PM_REMOVE) }.as_bool() && started.elapsed().as_secs() < 10 {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(message.wParam.0, 9, "the timer never fired");

        // SAFETY: the window of this thread.
        unsafe { DestroyWindow(window) }.expect("destroyed");
        let mut entry = fresh;
        assert_eq!(again(&mut entry, &look(at(real_quit(), 60))), After::Gone);
        TIMERS.hold(key).expect("free").take(key);
    }

    /// A group being closed keeps the watcher away from its own timers and from no others. More groups at once
    /// than there are places for keep it away from every timer of a group, and those are counted.
    #[test]
    fn a_group_being_closed_does_not_hold_back_the_others() {
        unsafe extern "system" fn nothing(_: *mut c_void, _: *mut c_void, _: *mut c_void) {}
        let _closing = one_test_closes_groups_at_a_time();
        real_functions();
        let mut timer: *mut c_void = std::ptr::null_mut();
        // SAFETY: a timer of no group for Windows, and a callback that does nothing.
        let status = unsafe {
            crate::originals::O_TPALLOC.get().expect("filled")(&raw mut timer, nothing as *const c_void, std::ptr::null(), std::ptr::null())
        };
        assert_eq!(status, 0);
        let set = |group: usize| {
            let armed = Armed::new(-60 * SECOND, 60_000, &at(real_quit() - 30 * SECOND, 1));
            let mut entry = Entry { key: Key::Pool { timer: timer as usize }, armed: Some(armed), how: How::Pool { window_ms: 0, group } };
            again(&mut entry, &look(at(real_quit(), 60)))
        };
        fn closing(from: usize, to: usize, then: &mut dyn FnMut()) {
            if from == to { then() } else { close_group(from, || closing(from + 1, to, then)) }
        }
        let mut seen = Vec::new();
        closing(0x1000, 0x1002, &mut || seen.extend([set(0x1001), set(0x2000), set(0)]));
        closing(0x1000, 0x1009, &mut || seen.extend([set(0x1001), set(0x2000), set(0)]));
        seen.push(set(0x1001));
        use After::{Behind, Gone, Right};
        assert_eq!(seen, [Gone, Right, Right, Gone, Behind, Right, Right]);
        // SAFETY: closes the timer of this test, once.
        unsafe { O_TPRELEASE.get().expect("filled")(timer) };
    }

    /// The memory of a thread-pool timer is gone the moment it is closed, by itself or with its group. So the
    /// table holds one from its creation on, and no longer than that.
    #[test]
    fn a_thread_pool_timer_is_known_for_exactly_as_long_as_it_lives() {
        unsafe extern "system" fn nothing(_: *mut c_void, _: *mut c_void, _: *mut c_void) {}
        let _closing = one_test_closes_groups_at_a_time();
        real_functions();
        let known = |timer: *mut c_void| TIMERS.hold(Key::Pool { timer: timer as usize }).expect("free").get(Key::Pool { timer: timer as usize }).is_some();
        let make = |environment: *const c_void| {
            let mut timer = 0usize;
            // SAFETY: room for a pointer, a callback that does nothing, and an environment that is null or lives
            // through the call.
            let status = unsafe { h_tp_alloc((&raw mut timer).cast(), nothing as *const c_void, std::ptr::null(), environment.cast()) };
            assert_eq!(status, 0);
            timer as *mut c_void
        };
        let alone = make(std::ptr::null());
        // SAFETY: a cleanup group of this test.
        let group = unsafe { CreateThreadpoolCleanupGroup() }.expect("a cleanup group");
        let environment = TP_CALLBACK_ENVIRON_V3 {
            Version: 3,
            CleanupGroup: group,
            CallbackPriority: TP_CALLBACK_PRIORITY_NORMAL,
            Size: size_of::<TP_CALLBACK_ENVIRON_V3>() as u32,
            ..Default::default()
        };
        let member = make((&raw const environment).cast());
        assert_eq!((known(alone), known(member)), (true, true));
        // SAFETY: closes what this test has made, once.
        unsafe { h_tp_group(group.0 as *mut c_void, 1, std::ptr::null_mut()) };
        assert_eq!((known(alone), known(member)), (true, false), "a group ends its own timers and no other");
        // SAFETY: as above.
        unsafe { h_tp_release(alone) };
        assert!(!known(alone));

        // One made before the hook was in: nobody would hear of its end, so it is not followed, and counted.
        let key = Key::Pool { timer: 0x5150 };
        let armed = Armed::new(-60 * SECOND, 0, &at(0, 1));
        let mut held = TIMERS.hold(key).expect("free");
        assert!(!remembered(&mut held, key, armed, How::Pool { window_ms: 0, group: 0 }));
        assert!(held.get(key).is_none());
    }

    /// Held by a test that closes a group, or that asks for an answer which differs while one is being closed:
    /// the groups being closed are one list for the whole process, and tests run on threads of one.
    fn one_test_closes_groups_at_a_time() -> std::sync::MutexGuard<'static, ()> {
        static CLOSES_GROUPS: std::sync::Mutex<()> = std::sync::Mutex::new(());
        CLOSES_GROUPS.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Window timers end with their thread or window and nobody says so. A shard full of such ones makes room.
    #[test]
    fn a_timer_whose_thread_is_gone_makes_room_for_another() {
        // No thread has a number this high, and the numbers of threads are multiples of four.
        let keys: Vec<Key> = (0..40_000).map(|n| Key::Thread { thread: 0x7000_0000 + 4 * n, id: 1 }).collect();
        let armed = Armed::new(-60 * SECOND, 60_000, &at(real_quit(), 1));
        let mut held = TIMERS.hold(keys[0]).expect("free");
        // Every key goes into the shard that is held, which is not where the detours would look for it, and
        // is enough to fill it.
        for &key in &keys[..200] {
            assert!(remembered(&mut held, key, armed, How::Thread), "no room for a timer although the others are gone");
        }
        for &key in &keys[..200] {
            held.take(key);
        }
    }
}
