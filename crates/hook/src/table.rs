//! The timers the application has set and Windows still owes it, remembered so that a jump or a change of
//! speed can set them again (ADR-36).
//!
//! A fixed table without an allocation, because the detours fill it. It is split by key into shards with a
//! lock each, so two threads that set two timers rarely meet. A shard's lock is held around the call that
//! sets the timer: the watcher sets timers again under the same lock, so a timer is never set from an old
//! clock after the watcher has been there, and never set again after the application has let it go.

use std::cell::UnsafeCell;
use std::mem::MaybeUninit;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use chrono_ctl::armed::Armed;
use windows::Win32::System::Threading::SwitchToThread;

use crate::follow::process_is_ending;
use crate::waits::pause;

/// Which timer an entry is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Key {
    /// A window timer, by its window and its number there.
    Window { window: usize, id: usize },
    /// A window timer set without a window, by the thread it belongs to and its number.
    Thread { thread: u32, id: usize },
    /// A kernel timer, by the application's handle to it.
    Waitable { handle: usize },
    /// A thread-pool timer, by its address. Remembered from its creation to its end, set or not.
    Pool { timer: usize },
}

/// What it takes to set a timer again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum How {
    Window {
        procedure: usize,
        /// The tolerance `SetCoalescableTimer` was given, `None` for `SetTimer`.
        tolerance: Option<u32>,
        /// The real time to put the full period back at, 0 when it stands (`follow::window_again`).
        settle_at: i64,
    },
    /// Only its own thread can set it again.
    Thread,
    Waitable {
        /// Whether a completion routine runs when it fires, on the thread that set it.
        routine: bool,
        resume: bool,
        tolerable: u32,
    },
    Pool {
        window_ms: u32,
        /// The cleanup group it was created in, 0 for none. The group ends its timers without naming them.
        group: usize,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub(crate) key: Key,
    /// When it fires, `None` for a thread-pool timer that is not set, or for too short a time to follow.
    pub(crate) armed: Option<Armed>,
    pub(crate) how: How,
}

impl Entry {
    /// Whether it fired its one time and is over. A thread-pool timer never is: it is there until it is closed.
    fn over(&self, real_now: i64) -> bool {
        !matches!(self.key, Key::Pool { .. })
            && self.armed.is_none_or(|armed| armed.period_ms <= 0 && armed.left(real_now) == 0)
    }
}

const SHARDS: usize = 64;
/// One bit of `Shard::live` each.
const SLOTS: usize = 32;

/// How long a thread waits for a shard: a short spin, a few turns given to other threads, then up to a second
/// of one-millisecond pauses. Counted in turns and not on a clock, so a process stopped in a debugger does
/// not run out of them.
const SPINS: u32 = 64;
const YIELDS: u32 = 64;
const PAUSES: u32 = 1_000;

/// Stand by for turn number `turn` of a wait. False when there is nobody left to wait for, because the process
/// is ending and its other threads are gone.
fn wait_a_turn(turn: u32) -> bool {
    if turn < SPINS {
        std::hint::spin_loop();
    } else if turn < SPINS + YIELDS {
        // SAFETY: gives up the rest of this thread's turn, and takes no argument.
        let _ = unsafe { SwitchToThread() };
    } else if process_is_ending() {
        return false;
    } else {
        pause(1);
    }
    true
}

struct Shard {
    held: AtomicBool,
    /// Which slots hold an entry, one bit each.
    live: AtomicU32,
    slots: UnsafeCell<[MaybeUninit<Entry>; SLOTS]>,
}

// SAFETY: `slots` is reached through `Held` alone, which holds the shard's lock.
unsafe impl Sync for Shard {}

impl Shard {
    const fn empty() -> Shard {
        Shard { held: AtomicBool::new(false), live: AtomicU32::new(0), slots: UnsafeCell::new([MaybeUninit::uninit(); SLOTS]) }
    }
}

/// The table. It is zeros until it is used, so a process pays for the pages it fills.
pub(crate) struct Table {
    shards: [Shard; SHARDS],
    /// Raised for good when a shard's lock never came free: a thread was ended or stopped while it held it.
    /// From then on nothing is remembered and nothing is set again, because an entry could be of a timer the
    /// application has let go of since.
    given_up: AtomicBool,
    /// The watcher is setting a timer at this moment. The lock of its shard keeps the application from letting
    /// that timer go, but only a table that is not given up has locks anybody waits for (`until_none_is_set`).
    setting: AtomicBool,
}

impl Table {
    pub(crate) const fn new() -> Table {
        Table {
            shards: [const { Shard::empty() }; SHARDS],
            given_up: AtomicBool::new(false),
            setting: AtomicBool::new(false),
        }
    }

    /// The shard of `key`, held until the answer drops. `None` once the table is given up, and in a process
    /// that is ending, whose other threads are gone with whatever they held. Either way the watcher is not
    /// setting a timer any more, so the caller may let one go.
    pub(crate) fn hold(&self, key: Key) -> Option<Held<'_>> {
        self.lock(&self.shards[shard_of(key)])
    }

    /// Whether nothing is remembered where `key` would be, so there is nothing to look for.
    pub(crate) fn nothing_near(&self, key: Key) -> bool {
        self.shards[shard_of(key)].live.load(Ordering::Acquire) == 0
    }

    /// Every shard that holds something, one at a time. Ends early when the table is given up.
    pub(crate) fn each(&self) -> impl Iterator<Item = Held<'_>> {
        self.shards.iter().filter(|shard| shard.live.load(Ordering::Acquire) != 0).map_while(|shard| self.lock(shard))
    }

    /// Whether nothing is remembered at all.
    pub(crate) fn is_empty(&self) -> bool {
        self.shards.iter().all(|shard| shard.live.load(Ordering::Acquire) == 0)
    }

    /// In one order with `setting` for every thread (`SeqCst`): whoever reads that the table is given up either
    /// finds the watcher setting a timer, or can be sure that it will not set one.
    pub(crate) fn given_up(&self) -> bool {
        self.given_up.load(Ordering::SeqCst)
    }

    fn lock<'t>(&'t self, shard: &'t Shard) -> Option<Held<'t>> {
        for turn in 0..SPINS + YIELDS + PAUSES {
            if self.given_up() {
                self.until_none_is_set();
                return None;
            }
            if shard.held.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_ok() {
                return Some(Held { shard, table: self });
            }
            if !wait_a_turn(turn) {
                return None;
            }
        }
        self.given_up.store(true, Ordering::SeqCst);
        self.until_none_is_set();
        None
    }

    /// Wait for the watcher to be through with the timer it is setting. It sets no other one, because the table
    /// is given up. One that does not come back was ended in the middle of it, and nobody waits for it twice.
    fn until_none_is_set(&self) {
        for turn in 0..SPINS + YIELDS + PAUSES {
            if !self.setting.load(Ordering::SeqCst) || !wait_a_turn(turn) {
                return;
            }
        }
        self.setting.store(false, Ordering::SeqCst);
    }
}

/// Which shard a key belongs to: its parts spread by two odd constants, the top six bits taken.
fn shard_of(key: Key) -> usize {
    let (kind, a, b) = match key {
        Key::Window { window, id } => (0u64, window as u64, id as u64),
        Key::Thread { thread, id } => (1, u64::from(thread), id as u64),
        Key::Waitable { handle } => (2, handle as u64, 0),
        Key::Pool { timer } => (3, timer as u64, 0),
    };
    let spread = (a ^ (kind << 62)).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ b.wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    (spread >> 58) as usize % SHARDS
}

/// One shard, held.
pub(crate) struct Held<'t> {
    shard: &'t Shard,
    table: &'t Table,
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        self.shard.held.store(false, Ordering::Release);
    }
}

impl Held<'_> {
    fn slot(&self, at: usize) -> *mut Entry {
        // SAFETY: `at` is below `SLOTS`, and the shard is held, so nobody else reaches the slots.
        unsafe { (*self.shard.slots.get()).as_mut_ptr().add(at).cast() }
    }

    fn live(&self) -> u32 {
        self.shard.live.load(Ordering::Relaxed)
    }

    /// Which slot holds `wanted`, of the ones that hold anything.
    fn find(&self, wanted: impl Fn(&Entry) -> bool) -> Option<usize> {
        let live = self.live();
        // SAFETY: a slot whose bit is up has been written, and the shard is held.
        (0..SLOTS).find(|&at| live & (1 << at) != 0 && wanted(unsafe { &*self.slot(at) }))
    }

    fn empty(&mut self, at: usize) {
        self.shard.live.store(self.live() & !(1 << at), Ordering::Release);
    }

    /// The entry of `key`, if there is one.
    pub(crate) fn get(&mut self, key: Key) -> Option<&mut Entry> {
        // SAFETY: a live slot of the shard, which this value holds for as long as the answer is borrowed.
        self.find(|entry| entry.key == key).map(|at| unsafe { &mut *self.slot(at) })
    }

    /// Forget the entry of `key`, if there is one.
    pub(crate) fn take(&mut self, key: Key) {
        if let Some(at) = self.find(|entry| entry.key == key) {
            self.empty(at);
        }
    }

    /// Remember `entry`, in place of the one its key had. False when there is no room: every slot holds a
    /// timer that is still there at `real_now`.
    #[must_use]
    pub(crate) fn put(&mut self, entry: Entry, real_now: i64) -> bool {
        let free = Some((!self.live()).trailing_zeros() as usize).filter(|&at| at < SLOTS);
        let own = self.find(|old| old.key == entry.key);
        let Some(at) = own.or(free).or_else(|| self.find(|old| old.over(real_now))) else {
            return false;
        };
        // SAFETY: a slot of the shard, which is held, and an entry holds nothing that would have to be dropped.
        unsafe { self.slot(at).write(entry) };
        self.shard.live.store(self.live() | (1 << at), Ordering::Release);
        true
    }

    /// Go through the entries, and forget the ones `keep` answers false for.
    pub(crate) fn go_through(&mut self, mut keep: impl FnMut(&mut Entry) -> bool) {
        for at in 0..SLOTS {
            // SAFETY: a slot whose bit is up has been written, and the shard is held.
            if self.live() & (1 << at) != 0 && !keep(unsafe { &mut *self.slot(at) }) {
                self.empty(at);
            }
        }
    }

    /// `go_through` for the watcher, which sets the timers it comes to. None any more once the table is given up:
    /// from then on the application lets its timers go without waiting for a lock.
    pub(crate) fn set_each(&mut self, mut set: impl FnMut(&mut Entry) -> bool) {
        let table = self.table;
        self.go_through(|entry| {
            table.setting.store(true, Ordering::SeqCst);
            let stays = table.given_up() || set(entry);
            table.setting.store(false, Ordering::SeqCst);
            stays
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono_ctl::armed::Clocks;
    use std::sync::mpsc::channel;
    use std::time::{Duration, Instant};

    const SECOND: i64 = 10_000_000;

    fn table() -> Box<Table> {
        // SAFETY: a table of zeros is an empty one: no lock held, no slot live, nothing given up.
        unsafe { Box::<Table>::new_zeroed().assume_init() }
    }

    fn entry(key: Key, due_s: i64, period_ms: i64) -> Entry {
        let now = Clocks { real: 0, session: 0, wall: 0, wall_m: 1, length_m: 1 };
        let how = How::Waitable { routine: false, resume: false, tolerable: 0 };
        Entry { key, armed: Some(Armed::new(-due_s * SECOND, period_ms, &now)), how }
    }

    fn period_of(table: &Table, key: Key) -> Option<i64> {
        table.hold(key).expect("free").get(key).and_then(|entry| entry.armed).map(|armed| armed.period_ms)
    }

    /// Keys of `make` that all fall into the shard of the first one, so a shard can be filled.
    fn keys_of_one_shard(n: usize, make: fn(usize) -> Key) -> Vec<Key> {
        let first = shard_of(make(0x1000));
        (0x1000..).map(make).filter(|&key| shard_of(key) == first).take(n).collect()
    }

    /// A timer set anew takes the place of its own entry, and one let go is forgotten.
    #[test]
    fn a_timer_has_one_entry_however_often_it_is_set() {
        let table = table();
        let key = Key::Window { window: 7, id: 1 };
        assert!(table.nothing_near(key) && table.is_empty());
        for period_ms in [1_000, 2_000] {
            assert!(table.hold(key).expect("free").put(entry(key, 1, period_ms), 0));
        }
        assert_eq!((period_of(&table, key), table.nothing_near(key)), (Some(2_000), false));
        table.hold(key).expect("free").take(Key::Window { window: 7, id: 2 });
        assert_eq!(period_of(&table, key), Some(2_000), "another timer of the window was let go");
        table.hold(key).expect("free").take(key);
        assert!(table.is_empty(), "the first setting left an entry behind");
    }

    /// A full shard makes room by dropping a timer that has fired its one time, and says so when it cannot.
    /// A timer that goes on is never dropped for another.
    #[test]
    fn a_full_shard_drops_only_a_timer_that_is_over() {
        let table = table();
        let keys = keys_of_one_shard(SLOTS + 2, |handle| Key::Waitable { handle });
        for (at, &key) in keys[..SLOTS].iter().enumerate() {
            // The fourth fires once, after a second. The others go on.
            let period_ms = if at == 3 { 0 } else { 1_000 };
            assert!(table.hold(key).expect("free").put(entry(key, 1, period_ms), 0));
        }
        let mut held = table.hold(keys[0]).expect("free");
        assert!(!held.put(entry(keys[SLOTS], 1, 1_000), SECOND - 1), "every timer still runs");
        assert!(held.put(entry(keys[SLOTS], 1, 1_000), SECOND));
        assert!(held.get(keys[3]).is_none() && held.get(keys[SLOTS]).is_some());
        assert!(!held.put(entry(keys[SLOTS + 1], 1, 1_000), 100 * SECOND));
    }

    /// A thread-pool timer that is not set, or has fired its one time, is still there and can be set again. Its
    /// place is not for another timer, because the hook would then no longer know of its end.
    #[test]
    fn a_thread_pool_timer_keeps_its_place_until_it_is_closed() {
        let table = table();
        let keys = keys_of_one_shard(SLOTS + 1, |timer| Key::Pool { timer });
        for &key in &keys[..SLOTS] {
            let idle = Entry { armed: None, how: How::Pool { window_ms: 0, group: 0 }, ..entry(key, 1, 0) };
            assert!(table.hold(key).expect("free").put(idle, 0));
        }
        let mut held = table.hold(keys[0]).expect("free");
        assert!(!held.put(entry(keys[SLOTS], 1, 0), 100 * SECOND));
        held.take(keys[5]);
        assert!(held.put(entry(keys[SLOTS], 1, 0), 100 * SECOND));
    }

    /// Going through a shard changes an entry in place and forgets the ones that are done.
    #[test]
    fn going_through_a_shard_changes_and_forgets_entries() {
        let table = table();
        let keys = keys_of_one_shard(3, |handle| Key::Waitable { handle });
        for &key in &keys {
            assert!(table.hold(key).expect("free").put(entry(key, 1, 1_000), 0));
        }
        for mut held in table.each() {
            held.go_through(|e| {
                *e = entry(e.key, 1, 5);
                e.key != keys[1]
            });
        }
        let periods: Vec<_> = keys.iter().map(|&key| period_of(&table, key)).collect();
        assert_eq!(periods, [Some(5), None, Some(5)]);
    }

    /// A lock that never comes free - its thread was ended under it - must not hang the application, and must
    /// not leave entries nobody can keep up to date in use.
    #[test]
    fn a_lock_nobody_gives_back_gives_the_table_up() {
        let table = table();
        let key = Key::Waitable { handle: 0x44 };
        assert!(table.hold(key).expect("free").put(entry(key, 1, 1_000), 0));
        std::mem::forget(table.hold(key).expect("free"));
        assert!(table.hold(key).is_none(), "the lock was taken twice");
        assert!(table.given_up());
        assert!(table.hold(Key::Waitable { handle: 0x48 }).is_none(), "nothing is remembered from here on");
        assert_eq!(table.each().count(), 0);
    }

    /// The application frees a timer once the table lets it go on. So a table that is given up at the moment the
    /// watcher is setting a timer lets nobody go on before that is done, and has the watcher set no other one.
    #[test]
    fn a_table_given_up_waits_for_the_timer_being_set() {
        let table = table();
        let keys = keys_of_one_shard(2, |timer| Key::Pool { timer });
        for &key in &keys {
            assert!(table.hold(key).expect("free").put(entry(key, 1, 1_000), 0));
        }
        let (table, times_set) = (&table, &AtomicU32::new(0));
        std::thread::scope(|scope| {
            let (inside, is_inside) = channel();
            scope.spawn(move || {
                table.hold(keys[0]).expect("free").set_each(|_| {
                    inside.send(()).expect("the test waits for it");
                    std::thread::sleep(Duration::from_millis(100));
                    times_set.fetch_add(1, Ordering::SeqCst);
                    true
                });
            });
            is_inside.recv().expect("the watcher sets the first timer");
            table.given_up.store(true, Ordering::SeqCst);
            assert!(table.hold(Key::Pool { timer: 0x5150 }).is_none());
            assert_eq!(times_set.load(Ordering::SeqCst), 1, "let go on in the middle of the first timer");
        });
        assert_eq!(times_set.load(Ordering::SeqCst), 1, "the second timer was set by a table that is given up");
    }

    /// A watcher that was ended in the middle of a timer holds the application up once, and not at every timer.
    #[test]
    fn a_watcher_that_does_not_come_back_is_waited_for_once() {
        let table = table();
        table.given_up.store(true, Ordering::SeqCst);
        table.setting.store(true, Ordering::SeqCst);
        let waited = || {
            let started = Instant::now();
            assert!(table.hold(Key::Waitable { handle: 0x44 }).is_none());
            started.elapsed()
        };
        let (first, second) = (waited(), waited());
        assert!(first > Duration::from_millis(500) && second < first / 10, "{first:?} and then {second:?}");
    }

    /// Many threads on few keys: each timer has one entry at most, and the locks lose nothing.
    #[test]
    fn threads_that_set_and_let_go_at_once_leave_no_trace() {
        let table = table();
        std::thread::scope(|scope| {
            for thread in 0..4usize {
                let table = &table;
                scope.spawn(move || {
                    for round in 0..2_000usize {
                        let key = Key::Waitable { handle: round % 7 };
                        let mut held = table.hold(key).expect("the table is not given up");
                        assert!(held.put(entry(key, 1, thread as i64 + 1), 0));
                        assert!(held.get(key).is_some(), "an entry put a moment ago is gone");
                        held.take(key);
                    }
                });
            }
        });
        assert!(table.is_empty());
    }
}
