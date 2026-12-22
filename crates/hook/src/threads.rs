//! The threads of the process the hook is in: which one is the program's main thread, and whether any
//! thread of the program still runs.
//!
//! Windows ends a process when its last thread ends, and the hook's watcher is one more thread in it. A
//! program that ends by returning from its entry point, without `ExitProcess`, would run on for as long as
//! the watcher does, so the watcher asks here what is left of the program and ends the process when the
//! answer is nothing (`watch::watcher_proc`).
//!
//! The threads the Windows loader starts for its own work are not the program's. They map libraries in
//! parallel, they come with the hook's own libraries as well, and Windows keeps an idle one for about a
//! minute. Counted as the program's, they held the session of a program that had ended for that minute, in
//! 6 of 60 sessions (measured 2026-12-22, `tools/probes/entry-return/repeat.py`).

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::{CloseHandle, ERROR_NO_MORE_FILES, FILETIME, HANDLE};
use windows::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, Thread32First, Thread32Next, THREADENTRY32,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId, GetExitCodeThread, GetThreadTimes, OpenThread,
    THREAD_QUERY_LIMITED_INFORMATION, THREAD_SYNCHRONIZE,
};
use windows::core::s;

use crate::clock::ft_to_i64;
use crate::waits::{WAIT_OBJECT_0_CODE, wait_raw, WAIT_TIMEOUT_CODE};

/// Where a thread's environment block keeps its flags (`SameTebFlags`). Not documented, and measured on
/// Windows 11 26300 and Windows Server 2025 26100, both bitnesses (`tools/probes/entry-return/tebflags.c`).
/// `trust_thread_flags` checks the place in every process before anything is decided on it.
#[cfg(target_pointer_width = "64")]
const SAME_TEB_FLAGS: usize = 0x17EE;
#[cfg(target_pointer_width = "32")]
const SAME_TEB_FLAGS: usize = 0xFCA;

/// The flag Windows gives the first thread of a process, and no other (phnt `ntpebteb.h`).
const INITIAL_THREAD: u16 = 0x0400;

/// The flag Windows gives a thread its loader starts for its own work (phnt `ntpebteb.h`).
const LOADER_WORKER: u16 = 0x2000;

/// Whether the flags were found where this file expects them, checked once on the main thread.
static THREAD_FLAGS_TRUSTED: AtomicBool = AtomicBool::new(false);

/// `ThreadBasicInformation`, the class of `NtQueryInformationThread` that answers where a thread's
/// environment block is.
const THREAD_BASIC_INFORMATION: u32 = 0;

/// What `ThreadBasicInformation` fills in (`THREAD_BASIC_INFORMATION`, phnt `ntpsapi.h`).
#[repr(C)]
struct ThreadBasics {
    exit_status: i32,
    teb: *mut c_void,
    process: usize,
    thread: usize,
    affinity: usize,
    priority: i32,
    base_priority: i32,
}

/// `NtQueryInformationThread` as ntdll exports it: the thread, the class, the buffer and its size, and
/// where the size written goes.
type NtQueryInformationThreadFn = unsafe extern "system" fn(HANDLE, u32, *mut c_void, u32, *mut u32) -> i32;

/// The flags in the environment block of `thread`, or `None` when they cannot be read. The block goes away
/// with its thread, so it is copied out by the system, which refuses a page that is gone, and not read
/// through a pointer.
fn thread_flags(thread: HANDLE) -> Option<u16> {
    unsafe {
        let ntdll = GetModuleHandleA(s!("ntdll.dll")).ok()?;
        let query = GetProcAddress(ntdll, s!("NtQueryInformationThread"))?;
        let query = std::mem::transmute::<unsafe extern "system" fn() -> isize, NtQueryInformationThreadFn>(query);
        let mut basics: ThreadBasics = std::mem::zeroed();
        let size = size_of::<ThreadBasics>() as u32;
        let asked = query(thread, THREAD_BASIC_INFORMATION, (&raw mut basics).cast(), size, std::ptr::null_mut());
        if asked < 0 || basics.teb.is_null() {
            return None;
        }
        let mut flags: u16 = 0;
        let at = basics.teb.cast::<u8>().wrapping_add(SAME_TEB_FLAGS);
        ReadProcessMemory(GetCurrentProcess(), at.cast(), (&raw mut flags).cast(), size_of::<u16>(), None)
            .ok()
            .map(|()| flags)
    }
}

/// Whether the main thread's flags read as a main thread's do: its own flag is up and the loader's is not.
fn flags_of_a_main_thread(flags: u16) -> bool {
    flags & INITIAL_THREAD != 0 && flags & LOADER_WORKER == 0
}

/// Check on the program's main thread that a thread's flags are where this file expects them. A Windows
/// that moves them leaves the check red, and every thread but the hook's own then counts as the program's:
/// the process lives until the loader's threads end by themselves.
pub(crate) fn trust_thread_flags(main_thread: HANDLE) {
    THREAD_FLAGS_TRUSTED.store(thread_flags(main_thread).is_some_and(flags_of_a_main_thread), Ordering::Relaxed);
}

/// How a thread ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ThreadEnd {
    /// When, in FILETIME units.
    at: u64,
    pub(crate) code: u32,
}

impl ThreadEnd {
    /// The later of two ends. The times are the machine's clock ticks, so of two ends in one tick it is the
    /// one asked about later.
    pub(crate) fn later(known: Option<Self>, asked: Option<Self>) -> Option<Self> {
        match (known, asked) {
            (Some(known), Some(asked)) if known.at > asked.at => Some(known),
            (known, asked) => asked.or(known),
        }
    }
}

/// How many threads of the program are held at a time. A program with more is waited for all the same,
/// because the threads are listed again when the held ones have ended.
const HELD_THREADS: usize = 64;

/// Threads of the program, each held open, so how it ended can be asked after it has. An array and not a
/// list on the heap: the watcher must not wait for a heap lock that a thread of the program took with it.
pub(crate) struct Threads([Option<HANDLE>; HELD_THREADS]);

impl Threads {
    /// This one thread, or none.
    pub(crate) fn new(thread: Option<HANDLE>) -> Self {
        let mut held = [None; HELD_THREADS];
        held[0] = thread;
        Threads(held)
    }

    /// The one to wait on, or `None` when none is held.
    pub(crate) fn first(&self) -> Option<HANDLE> {
        self.0.iter().flatten().next().copied()
    }

    /// Where one more can be put, or `None` when there is no room.
    pub(crate) fn room(&mut self) -> Option<&mut Option<HANDLE>> {
        self.0.iter_mut().find(|slot| slot.is_none())
    }

    /// Let go of the one waited on without closing its handle.
    pub(crate) fn forget_first(&mut self) {
        if let Some(slot) = self.0.iter_mut().find(|slot| slot.is_some()) {
            *slot = None;
        }
    }

    /// Let go of those that have ended, and say how the last of them to end did.
    pub(crate) fn take_ended(&mut self) -> Option<ThreadEnd> {
        let mut last = None;
        for slot in &mut self.0 {
            if let Some(thread) = slot.take_if(|thread| unsafe { wait_raw(*thread, 0) } == WAIT_OBJECT_0_CODE) {
                last = ThreadEnd::later(last, thread_end(thread));
                let _ = unsafe { CloseHandle(thread) };
            }
        }
        last
    }
}

impl Drop for Threads {
    fn drop(&mut self) {
        for thread in self.0.iter_mut().filter_map(Option::take) {
            let _ = unsafe { CloseHandle(thread) };
        }
    }
}

/// What is left of the program in its process.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Left {
    /// Threads of the program run, and are held now.
    Runs,
    /// Nothing: every other thread is one the Windows loader started for its own work.
    Nothing,
    /// The threads could not all be asked, or one of them ended since they were listed and may have started
    /// another first. To be asked again.
    Unsure,
}

/// What one listed thread turned out to be.
enum Listed {
    /// It runs and is the program's. The handle is open.
    Program(HANDLE),
    /// It runs and is the loader's.
    Loader,
    /// It ended since the listing, or cannot be opened.
    Unknown,
}

/// Look at thread `id` of this process.
fn look_at(id: u32) -> Listed {
    unsafe {
        let Ok(thread) = OpenThread(THREAD_SYNCHRONIZE | THREAD_QUERY_LIMITED_INFORMATION, false, id) else {
            return Listed::Unknown;
        };
        let loaders = THREAD_FLAGS_TRUSTED.load(Ordering::Relaxed)
            && thread_flags(thread).is_some_and(|flags| flags & LOADER_WORKER != 0);
        // Asked last, so a thread that ended while it was looked at is not taken for a running one.
        let runs = wait_raw(thread, 0) == WAIT_TIMEOUT_CODE;
        if runs && !loaders {
            return Listed::Program(thread);
        }
        let _ = CloseHandle(thread);
        if runs { Listed::Loader } else { Listed::Unknown }
    }
}

/// What is left of the program: its threads that run, put into `threads` as far as there is room, or
/// nothing. Every other thread of the process counts as the program's but the one asking, which is the
/// hook's watcher, and the loader's own.
///
/// This lists every thread of the machine, which took 14 ms with 6 600 of them (measured 2026-12-22), so it
/// is asked when the threads held have ended and not on a timer.
pub(crate) fn program_left(threads: &mut Threads) -> Left {
    let own = unsafe { GetCurrentThreadId() };
    let mut sure = true;
    let listed = for_each_thread(|id| {
        if id != own
            && let Some(room) = threads.room()
        {
            match look_at(id) {
                Listed::Program(thread) => *room = Some(thread),
                Listed::Loader => {}
                Listed::Unknown => sure = false,
            }
        }
    });
    match threads.first() {
        Some(_) => Left::Runs,
        None if listed && sure => Left::Nothing,
        None => Left::Unsure,
    }
}

/// Call `each` with the id of every thread of this process. `false` when the list could not be read to its
/// end, so what was not in it is not known.
fn for_each_thread(mut each: impl FnMut(u32)) -> bool {
    unsafe {
        let pid = GetCurrentProcessId();
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) else {
            return false;
        };
        let mut entry = THREADENTRY32 { dwSize: size_of::<THREADENTRY32>() as u32, ..Default::default() };
        let mut listed = Thread32First(snapshot, &mut entry);
        while listed.is_ok() {
            if entry.th32OwnerProcessID == pid {
                each(entry.th32ThreadID);
            }
            listed = Thread32Next(snapshot, &mut entry);
        }
        let _ = CloseHandle(snapshot);
        listed.is_err_and(|e| e.code() == ERROR_NO_MORE_FILES.to_hresult())
    }
}

/// The id of this process's main thread: the oldest of its threads but the one running this, because the
/// main thread is created with the process and every other thread after it. `None` when the threads
/// cannot be listed, or when the creation time of one of them cannot be read: that one could be the main
/// thread, and the oldest of the rest would then be another thread, whose end the watcher would take for
/// the program's and whose queue the zone read would go to. Without an id the watcher waits on the core
/// alone and the zone read is reported as not made, which is the safe direction. A thread that ended
/// between the listing and the question counts as unreadable too.
pub(crate) fn main_thread_id() -> Option<u32> {
    let own = unsafe { GetCurrentThreadId() };
    let mut oldest: Option<(u64, u32)> = None;
    let mut unreadable = false;
    let listed = for_each_thread(|id| {
        if id != own {
            match thread_created(id) {
                Some(created) if oldest.is_none_or(|(at, _)| created < at) => oldest = Some((created, id)),
                Some(_) => {}
                None => unreadable = true,
            }
        }
    });
    if unreadable || !listed { None } else { oldest.map(|(_, id)| id) }
}

/// When thread `id` was created, in FILETIME units, or `None` when it cannot be read.
fn thread_created(id: u32) -> Option<u64> {
    unsafe {
        let thread = OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, id).ok()?;
        let times = thread_times(thread);
        let _ = CloseHandle(thread);
        times.map(|(created, _)| created)
    }
}

/// When `thread` was created and when it ended, in FILETIME units, or `None` when the handle cannot say.
/// The second is meaningless while the thread runs.
fn thread_times(thread: HANDLE) -> Option<(u64, u64)> {
    let (mut created, mut ended, mut kernel, mut user) =
        (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    unsafe { GetThreadTimes(thread, &mut created, &mut ended, &mut kernel, &mut user) }.ok()?;
    Some((ft_to_i64(created) as u64, ft_to_i64(ended) as u64))
}

/// How `thread`, which has ended, did, or `None` when the handle cannot say.
fn thread_end(thread: HANDLE) -> Option<ThreadEnd> {
    let (_, at) = thread_times(thread)?;
    let mut code: u32 = 0;
    unsafe { GetExitCodeThread(thread, &mut code) }.ok()?;
    Some(ThreadEnd { at, code })
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Threading::{ResumeThread, WaitForSingleObject};

    /// `NtCreateThreadEx` as ntdll exports it (phnt `ntpsapi.h`): the only way to start a thread the way the
    /// Windows loader starts its own.
    type NtCreateThreadExFn = unsafe extern "system" fn(
        *mut HANDLE,
        u32,
        *const c_void,
        HANDLE,
        unsafe extern "system" fn(*mut c_void) -> u32,
        *mut c_void,
        u32,
        usize,
        usize,
        usize,
        *mut c_void,
    ) -> i32;

    const THREAD_ALL_ACCESS: u32 = 0x1F_FFFF;
    const CREATE_SUSPENDED: u32 = 0x1;
    /// `THREAD_CREATE_FLAGS_LOADER_WORKER`.
    const CREATE_LOADER_WORKER: u32 = 0x10;

    unsafe extern "system" fn nothing(_: *mut c_void) -> u32 {
        5
    }

    /// A suspended thread of this process, started with `flags`.
    fn suspended(flags: u32) -> HANDLE {
        unsafe {
            let ntdll = GetModuleHandleA(s!("ntdll.dll")).expect("ntdll is in every process");
            let create = GetProcAddress(ntdll, s!("NtCreateThreadEx")).expect("ntdll exports NtCreateThreadEx");
            let create = std::mem::transmute::<unsafe extern "system" fn() -> isize, NtCreateThreadExFn>(create);
            let mut thread = HANDLE::default();
            let none = std::ptr::null_mut();
            let flags = flags | CREATE_SUSPENDED;
            let made =
                create(&mut thread, THREAD_ALL_ACCESS, none, GetCurrentProcess(), nothing, none, flags, 0, 0, 0, none);
            assert!(made >= 0, "NtCreateThreadEx answered {made:#x}");
            thread
        }
    }

    /// Lets a suspended thread run to its end, and gives the code it ended with.
    fn finish(thread: HANDLE) -> Option<u32> {
        unsafe {
            ResumeThread(thread);
            assert_eq!(WaitForSingleObject(thread, 10_000).0, 0, "the thread did not end");
            let code = thread_end(thread).map(|end| end.code);
            let _ = CloseHandle(thread);
            code
        }
    }

    /// Windows marks the threads its loader starts and the first thread of a process, both in the word this
    /// file reads. The place of that word is not documented, so this is the measurement on whatever Windows
    /// runs the tests: red here means the offset moved, not that the program is wrong.
    #[test]
    fn the_flags_tell_the_loaders_threads_and_the_main_thread_from_the_others() {
        let (plain, loaders) = (suspended(0), suspended(CREATE_LOADER_WORKER));
        let (plain_flags, loader_flags) = (thread_flags(plain), thread_flags(loaders));
        let codes = (finish(plain), finish(loaders));
        assert_eq!(plain_flags.map(|f| f & (LOADER_WORKER | INITIAL_THREAD)), Some(0), "{plain_flags:x?}");
        assert_eq!(loader_flags.map(|f| f & (LOADER_WORKER | INITIAL_THREAD)), Some(LOADER_WORKER), "{loader_flags:x?}");
        assert_eq!(codes, (Some(5), Some(5)));

        // The other tests of this program start and end threads meanwhile, and a thread that ends while the
        // threads are asked leaves the answer open.
        let id = (0..200).find_map(|_| main_thread_id()).expect("the main thread of the test program can be found");
        let main = unsafe { OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, id) }.expect("and opened");
        let flags = thread_flags(main);
        let _ = unsafe { CloseHandle(main) };
        assert!(flags.is_some_and(flags_of_a_main_thread), "{flags:x?}");
    }

    /// The flags are believed only where the main thread's look like a main thread's. A word read from
    /// anywhere else is a zero, every bit, or a thread that is not the first one.
    #[test]
    fn a_word_that_is_not_a_main_threads_flags_is_not_believed() {
        assert!(flags_of_a_main_thread(0x0420), "a 64-bit main thread, as measured");
        assert!(flags_of_a_main_thread(0x0620), "a 32-bit main thread, as measured");
        for elsewhere in [0, u16::MAX, LOADER_WORKER, 0x0020] {
            assert!(!flags_of_a_main_thread(elsewhere), "{elsewhere:#x} was believed");
        }
    }

    /// A thread the Windows loader started is not the program's, and only while the flags are trusted: where
    /// they could not be checked, it counts as the program's and is waited for.
    #[test]
    fn a_loader_thread_is_the_programs_only_where_the_flags_cannot_be_trusted() {
        let loaders = suspended(CREATE_LOADER_WORKER);
        let id = unsafe { windows::Win32::System::Threading::GetThreadId(loaders) };
        THREAD_FLAGS_TRUSTED.store(false, Ordering::Relaxed);
        let untrusted = look_at(id);
        THREAD_FLAGS_TRUSTED.store(true, Ordering::Relaxed);
        let trusted = look_at(id);
        THREAD_FLAGS_TRUSTED.store(false, Ordering::Relaxed);
        finish(loaders);
        assert!(matches!(trusted, Listed::Loader), "a loader's thread counted as the program's");
        let Listed::Program(thread) = untrusted else { panic!("an unchecked flag was believed") };
        let _ = unsafe { CloseHandle(thread) };
    }

    /// A thread that has ended reads as unknown and not as running or as the loader's, because it may have
    /// started another one since the threads were listed. This program has threads of its own, so what is
    /// left of it is one of them.
    #[test]
    fn a_running_program_has_a_thread_left_and_an_ended_thread_is_not_one() {
        let mut threads = Threads::new(None);
        assert_eq!(program_left(&mut threads), Left::Runs, "this test program runs, and none of its threads was found");
        assert!(threads.first().is_some());

        let ended = suspended(0);
        let id = unsafe { windows::Win32::System::Threading::GetThreadId(ended) };
        unsafe { ResumeThread(ended) };
        assert_eq!(unsafe { WaitForSingleObject(ended, 10_000) }.0, 0);
        assert!(matches!(look_at(id), Listed::Unknown), "a thread that has ended was taken for a running one");
        let _ = unsafe { CloseHandle(ended) };
    }
}
