//! Whether a thread has come to the code it was started for, read from its stack (ADR-40).
//!
//! A thread begins in the loader, on a stack whose top holds the registers it is to go on with, among them the
//! address of `RtlUserThreadStart`. When the loader is done the thread goes on there and through
//! `BaseThreadInitThunk` into its own code, and the addresses those two are returned to stand at the top of its
//! stack for as long as that code runs. Both are exported by name, and the system libraries sit at the same
//! address in every process of one bitness, so the two are looked for by the addresses they have here.
//!
//! It matters for a process that is caught while it starts and not made suspended: a call queued on its main
//! thread is delivered before the program's entry point when the thread is still in the loader, and when the
//! program happens to wait when it is not. Only the first of the two has read no clock.

use std::ffi::c_void;
use std::ops::Range;

use windows::core::{s, PCSTR};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};

/// `ThreadBasicInformation`, the class of `NtQueryInformationThread` that answers where a thread's
/// environment block is.
const THREAD_BASIC_INFORMATION: u32 = 0;

/// What `ThreadBasicInformation` fills in (`THREAD_BASIC_INFORMATION`, phnt `ntpsapi.h`).
#[repr(C)]
struct ThreadBasics {
    exit_status: i32,
    teb: usize,
    process: usize,
    thread: usize,
    affinity: usize,
    priority: i32,
    base_priority: i32,
}

/// `NtQueryInformationThread` as ntdll exports it: the thread, the class, the buffer and its size, and where
/// the size written goes.
type NtQueryInformationThreadFn = unsafe extern "system" fn(HANDLE, u32, *mut c_void, u32, *mut u32) -> i32;

/// The start of a thread's environment block, which is its `NT_TIB` (`winnt.h`), as far as it is read.
#[repr(C)]
#[derive(Default, Clone, Copy)]
struct ThreadBlock {
    exceptions: usize,
    stack_base: usize,
    stack_limit: usize,
    subsystem: usize,
    fiber: usize,
    user: usize,
    /// The block's own address, by which it is known to be one.
    itself: usize,
}

/// The size of a page, the unit a stack grows in.
const PAGE: usize = 4096;

/// How much of the top of a stack is looked through. The registers a thread goes on with take under 4 KB with
/// everything a processor of today adds to them.
const PAGES: usize = 4;

/// How far into one of the two functions the address it is returned to can stand. Both are short and do little
/// else than make that one call.
const CALL_WITHIN: usize = 0x60;

/// How far a thread has come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stage {
    /// It is in the loader, and its own code has not run.
    Loader,
    /// It is in its own code.
    Program,
    /// Its stack does not say. A thread that has not run at all is one of these.
    Unknown,
}

/// How far the thread has come.
///
/// # Safety
/// `process` must be open for reading its memory, of this process's bitness, and `thread` be one of its
/// threads, open for queries. The thread must not be running on: it is suspended, or waits.
pub(crate) unsafe fn stage_of(process: HANDLE, thread: HANDLE) -> Stage { unsafe {
    let read = Marks::resolve().zip(top_of_stack(process, thread));
    read.map_or(Stage::Unknown, |(marks, words)| marks.read(&words))
}}

/// What the top of a stack is told by.
struct Marks {
    /// Where a thread goes on once the loader is done.
    goes_on_at: usize,
    /// Where the two functions its own code is under are returned to.
    returns_to: [Range<usize>; 2],
}

impl Marks {
    fn resolve() -> Option<Marks> {
        let start = export(s!("ntdll.dll"), s!("RtlUserThreadStart"))?;
        let thunk = export(s!("kernel32.dll"), s!("BaseThreadInitThunk"))?;
        let inside = |function: usize| function + 1..function + CALL_WITHIN;
        Some(Marks { goes_on_at: start, returns_to: [inside(start), inside(thunk)] })
    }

    /// Its own code wins: the registers the thread was to go on with can still be read where they stood.
    fn read(&self, words: &[usize]) -> Stage {
        if words.iter().any(|word| self.returns_to.iter().any(|range| range.contains(word))) {
            Stage::Program
        } else if words.contains(&self.goes_on_at) {
            Stage::Loader
        } else {
            Stage::Unknown
        }
    }
}

/// The address of a function a module every process has loaded exports.
fn export(module: PCSTR, name: PCSTR) -> Option<usize> {
    // SAFETY: both names end in a zero, and the address is not called here.
    unsafe { GetProcAddress(GetModuleHandleA(module).ok()?, name).map(|function| function as usize) }
}

/// The words at the top of the thread's stack, as many of them as are there.
///
/// # Safety
/// As [`stage_of`].
unsafe fn top_of_stack(process: HANDLE, thread: HANDLE) -> Option<Vec<usize>> { unsafe {
    let at = thread_block(thread)?;
    let mut block = ThreadBlock::default();
    copy(process, at, std::slice::from_mut(&mut block))?;
    if block.itself != at || block.stack_base % PAGE != 0 {
        return None;
    }
    let mut words = Vec::new();
    for page in 1..=PAGES {
        let mut read = [0usize; PAGE / size_of::<usize>()];
        // A stack is there as far down as the thread has been.
        let Some(()) = block.stack_base.checked_sub(page * PAGE).and_then(|at| copy(process, at, &mut read)) else { break };
        words.extend_from_slice(&read);
    }
    Some(words)
}}

/// Where the environment block of the thread is.
///
/// # Safety
/// `thread` must be open for queries.
unsafe fn thread_block(thread: HANDLE) -> Option<usize> { unsafe {
    let ntdll = GetModuleHandleA(s!("ntdll.dll")).ok()?;
    let query = GetProcAddress(ntdll, s!("NtQueryInformationThread"))?;
    let query = std::mem::transmute::<unsafe extern "system" fn() -> isize, NtQueryInformationThreadFn>(query);
    let mut basics: ThreadBasics = std::mem::zeroed();
    let size = size_of::<ThreadBasics>() as u32;
    let asked = query(thread, THREAD_BASIC_INFORMATION, (&raw mut basics).cast(), size, std::ptr::null_mut());
    (asked >= 0 && basics.teb != 0).then_some(basics.teb)
}}

/// Copy what is at `from` in the process into `to`, all of it or nothing.
///
/// # Safety
/// `process` must be open for reading its memory, and any bits must make a `T`.
unsafe fn copy<T: Copy>(process: HANDLE, from: usize, to: &mut [T]) -> Option<()> { unsafe {
    ReadProcessMemory(process, from as *const c_void, to.as_mut_ptr().cast(), size_of_val(to), None).ok()
}}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::park::{Park, Parking};
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        ResumeThread, SleepEx, TerminateProcess, CREATE_SUSPENDED, INFINITE, PROCESS_ALL_ACCESS,
    };

    /// A program held where a session holds one it starts: its main thread waits with the program ahead of it.
    #[test]
    fn a_program_held_before_its_entry_point_is_told_from_one_that_runs() {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let path = format!(r"{root}\System32\PING.EXE");
        let args = ["-n".to_string(), "30".into(), "127.0.0.1".into()];
        let stdio = crate::TargetStdio::Discarded;
        let target = crate::Target { path: &path, args: &args, cwd: None, env: &[], stdio, script: Default::default() };
        let (app, line) = crate::launch::launch_line(&target).expect("a command line");
        // SAFETY: the handles are the creator's own, closed once at the end, and the thread waits or is
        // suspended whenever its stack is read.
        unsafe {
            let started = crate::launch::create_process(&app, &line, &target, CREATE_SUSPENDED, None).expect("ping starts");
            let (process, thread) = (started.hProcess, started.hThread);
            let parking = Parking::put_on(process, thread).expect("a park");
            ResumeThread(thread);
            let parked = parking.wait(process, 10_000);
            let before = stage_of(process, thread);
            parking.release().expect("it goes on");
            // It is in its own code within milliseconds, and pings for half a minute.
            let began = std::time::Instant::now();
            while stage_of(process, thread) != Stage::Program && began.elapsed().as_secs() < 10 {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            let after = stage_of(process, thread);
            let _ = TerminateProcess(process, 0);
            let _ = CloseHandle(thread);
            let _ = CloseHandle(process);
            assert_eq!((parked, before, after), (Park::Parked, Stage::Loader, Stage::Program));
        }
    }

    /// The mistake this is for: the call that is to hold a program before its entry point reaches a thread
    /// that has been running its own code and waits for something.
    #[test]
    fn a_thread_that_is_held_while_it_waits_is_not_before_its_code() {
        // SAFETY: the calls are put on a thread of this process, which goes on when the park is released, and
        // whose handle its owner keeps until it is joined.
        unsafe {
            let (tell, runs) = std::sync::mpsc::channel();
            let waits = std::thread::spawn(move || {
                tell.send(()).expect("the test listens");
                SleepEx(INFINITE, true)
            });
            // Calls that find the thread in the loader are delivered there, and it would sleep for good.
            runs.recv().expect("it runs its own code");
            let thread = HANDLE(waits.as_raw_handle());
            // A handle of its own, because Windows waits on no pseudo-handle beside another object.
            let own = crate::access::open_process(std::process::id(), PROCESS_ALL_ACCESS).expect("this process");
            let own = HANDLE(own.as_raw_handle());
            let parking = Parking::put_on(own, thread).expect("a park");
            assert_eq!(parking.wait(own, 10_000), Park::Parked);
            let stage = stage_of(own, thread);
            parking.release().expect("it goes on");
            waits.join().expect("the thread ends");
            assert_eq!(stage, Stage::Program, "a thread in its own code was taken for one in the loader");
        }
    }

    /// What is left of the loader on the stack of a program that runs does not make it one that does not.
    #[test]
    fn a_stack_says_how_far_its_thread_is_or_nothing() {
        let marks = Marks { goes_on_at: 0x1000, returns_to: [0x1001..0x1060, 0x2001..0x2060] };
        assert_eq!(marks.read(&[7, 0x1000, 0]), Stage::Loader);
        assert_eq!(marks.read(&[0x2014, 0x1000]), Stage::Program);
        assert_eq!(marks.read(&[0x1021]), Stage::Program);
        assert_eq!(marks.read(&[7, 0]), Stage::Unknown);
        assert_eq!(marks.read(&[]), Stage::Unknown);
    }
}
