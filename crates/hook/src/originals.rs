//! The system functions the hook stands in front of: their signatures, and the trampoline each detour
//! reaches the original through. A slot is filled before its detour is enabled, and never again.

use std::ffi::c_void;
use std::sync::OnceLock;

use windows::Win32::Foundation::{FILETIME, HANDLE, SYSTEMTIME};
use windows::Win32::System::Threading::PROCESS_INFORMATION;
use windows::Win32::System::Time::{DYNAMIC_TIME_ZONE_INFORMATION, TIME_ZONE_INFORMATION};

pub(crate) type FtFn = unsafe extern "system" fn(*mut FILETIME);
pub(crate) type StFn = unsafe extern "system" fn(*mut SYSTEMTIME);
pub(crate) type NtqstFn = unsafe extern "system" fn(*mut i64) -> i32;
pub(crate) type TziFn = unsafe extern "system" fn(*mut TIME_ZONE_INFORMATION) -> u32;
pub(crate) type DtziFn = unsafe extern "system" fn(*mut DYNAMIC_TIME_ZONE_INFORMATION) -> u32;
pub(crate) type TziForYearFn =
    unsafe extern "system" fn(u16, *const DYNAMIC_TIME_ZONE_INFORMATION, *mut TIME_ZONE_INFORMATION) -> i32;
pub(crate) type StslFn = unsafe extern "system" fn(*const TIME_ZONE_INFORMATION, *const SYSTEMTIME, *mut SYSTEMTIME) -> i32;
pub(crate) type StslexFn = unsafe extern "system" fn(*const DYNAMIC_TIME_ZONE_INFORMATION, *const SYSTEMTIME, *mut SYSTEMTIME) -> i32;
pub(crate) type FtConvFn = unsafe extern "system" fn(*const FILETIME, *mut FILETIME) -> i32;
pub(crate) type TickFn = unsafe extern "system" fn() -> u64;
pub(crate) type Tick32Fn = unsafe extern "system" fn() -> u32;
pub(crate) type QuitFn = unsafe extern "system" fn(*mut u64) -> i32;
// QueryInterruptTime, QueryInterruptTimePrecise and QueryUnbiasedInterruptTimePrecise (kernelbase only):
// `void (PULONGLONG)`, no BOOL - the Windows SDK declaration, as the windows crate carries it (R5-F4).
pub(crate) type InterruptFn = unsafe extern "system" fn(*mut u64);
pub(crate) type SleepFn = unsafe extern "system" fn(u32);
pub(crate) type SleepExFn = unsafe extern "system" fn(u32, i32) -> u32;
// NtDelayExecution(BOOLEAN Alertable, PLARGE_INTEGER Interval) -> NTSTATUS. Interval is 100 ns:
// negative = relative delay (scaled), positive = absolute deadline (passed through).
pub(crate) type NtDelayFn = unsafe extern "system" fn(u8, *const i64) -> i32;
// NtQuerySystemInformation(SystemInformationClass, SystemInformation, SystemInformationLength,
// ReturnLength) -> NTSTATUS. A multiplexer - we only touch class SystemTimeOfDayInformation.
pub(crate) type NtQsiFn = unsafe extern "system" fn(i32, *mut c_void, u32, *mut u32) -> i32;
// WaitForSingleObject(HANDLE, DWORD dwMilliseconds) -> DWORD. Object wait (ADR-7 class B), the first of a
// family with different argument shapes below.
pub(crate) type WfsoFn = unsafe extern "system" fn(HANDLE, u32) -> u32;
pub(crate) type WfsoexFn = unsafe extern "system" fn(HANDLE, u32, i32) -> u32;
pub(crate) type WfmoFn = unsafe extern "system" fn(u32, *const HANDLE, i32, u32) -> u32;
pub(crate) type WfmoexFn = unsafe extern "system" fn(u32, *const HANDLE, i32, u32, i32) -> u32;
pub(crate) type SoawFn = unsafe extern "system" fn(HANDLE, HANDLE, u32, i32) -> u32;
// MsgWaitForMultipleObjects(nCount, pHandles, fWaitAll, dwMilliseconds, dwWakeMask) -> DWORD.
// MsgWaitForMultipleObjectsEx(nCount, pHandles, dwMilliseconds, dwWakeMask, dwFlags) -> DWORD - no
// fWaitAll, args reordered (MS Learn, winuser.h). Both user32.
pub(crate) type MwfmoFn = unsafe extern "system" fn(u32, *const HANDLE, i32, u32, u32) -> u32;
pub(crate) type MwfmoexFn = unsafe extern "system" fn(u32, *const HANDLE, u32, u32, u32) -> u32;
// The four waits that were neither scaled nor counted until 2026-09-08 - a target that blocks on any
// of them was simply invisible to the audit, which is the silent non-coverage the product rules out.
// Signatures from MS Learn (synchapi.h, winsock2.h), argument shapes forwarded untouched:
//   SleepConditionVariableSRW(PCONDITION_VARIABLE, PSRWLOCK, DWORD dwMilliseconds, ULONG Flags) -> BOOL
//   SleepConditionVariableCS(PCONDITION_VARIABLE, PCRITICAL_SECTION, DWORD dwMilliseconds) -> BOOL
//   WaitOnAddress(volatile VOID*, PVOID, SIZE_T, DWORD dwMilliseconds) -> BOOL
//   WSAWaitForMultipleEvents(DWORD, const WSAEVENT*, BOOL, DWORD dwTimeout, BOOL fAlertable) -> DWORD
// The three pointer parameters are opaque here and never dereferenced. `SIZE_T` is pointer-wide, so
// it is `usize` and differs between the two targets - which is why both are built.
pub(crate) type ScvsrwFn = unsafe extern "system" fn(*mut c_void, *mut c_void, u32, u32) -> i32;
pub(crate) type ScvcsFn = unsafe extern "system" fn(*mut c_void, *mut c_void, u32) -> i32;
pub(crate) type WoaFn = unsafe extern "system" fn(*const c_void, *const c_void, usize, u32) -> i32;
pub(crate) type WsawfmeFn = unsafe extern "system" fn(u32, *const HANDLE, i32, u32, i32) -> u32;
// The waits on a completion port (MS Learn, ioapiset.h). The key is pointer-wide, the overlapped pointer and
// the entries are opaque here:
//   GetQueuedCompletionStatus(HANDLE, LPDWORD, PULONG_PTR, LPOVERLAPPED*, DWORD dwMilliseconds) -> BOOL
//   GetQueuedCompletionStatusEx(HANDLE, LPOVERLAPPED_ENTRY, ULONG, PULONG, DWORD dwMilliseconds, BOOL fAlertable) -> BOOL
pub(crate) type GqcsFn = unsafe extern "system" fn(HANDLE, *mut u32, *mut usize, *mut *mut c_void, u32) -> i32;
pub(crate) type GqcsexFn = unsafe extern "system" fn(HANDLE, *mut c_void, u32, *mut u32, u32, i32) -> i32;
// SetWaitableTimer(hTimer, *lpDueTime, lPeriod, pfnCompletionRoutine, lpArg, fResume) -> BOOL. The
// due time is a 100 ns LARGE_INTEGER (positive = absolute FILETIME instant, negative = relative) -
// lPeriod is milliseconds (0 = one-shot). SetWaitableTimerEx drops fResume and adds a REASON_CONTEXT
// and a ULONG TolerableDelay (MS Learn, synchapi.h). We forward the callback/arg/context opaquely
// (never read them), so c_void pointers are enough. ADR-7 class C: due-time + period scaled.
pub(crate) type SwtFn = unsafe extern "system" fn(HANDLE, *const i64, i32, *const c_void, *const c_void, i32) -> i32;
pub(crate) type SwtexFn =
    unsafe extern "system" fn(HANDLE, *const i64, i32, *const c_void, *const c_void, *const c_void, u32) -> i32;
// SetTimer(hWnd, nIDEvent, uElapse, lpTimerFunc) -> UINT_PTR (user32). uElapse is a relative interval
// in ms (no absolute form, no INFINITE) - the HWND, timer id, and TIMERPROC are forwarded opaquely.
// ADR-7 class C: uElapse scaled by M so WM_TIMER arrives in step with the fake clock.
pub(crate) type SetTimerFn = unsafe extern "system" fn(*mut c_void, usize, u32, *const c_void) -> usize;
// timeSetEvent(uDelay, uResolution, lpTimeProc, dwUser, fuEvent) -> MMRESULT (winmm). ADR-7 class C,
// OBSERVED not scaled: uDelay is a relative delay in ms, but scaling it would shift audio/MIDI timing
// (the winmm cost ADR-2 avoids, like timeGetTime), so the detour only counts and forwards untouched.
// All args are opaque to us (lpTimeProc is a callback or an event handle depending on fuEvent).
pub(crate) type TimeSetEventFn = unsafe extern "system" fn(u32, u32, *const c_void, usize, u32) -> u32;
// timeGetTime() -> DWORD (winmm): milliseconds since Windows started, the coarse clock a media stack or
// a game engine reads after raising the timer resolution with timeBeginPeriod. Scaled on the duration
// axis since 2026-09-07 - it is the same quantity as GetTickCount, and leaving it real made an
// application's own duration axis disagree with itself by the multiplier. Takes no argument, so the
// detour is a pure substitution with nothing to translate.
pub(crate) type TimeGetTimeFn = unsafe extern "system" fn() -> u32;
// NtDeviceIoControlFile(FileHandle, Event, ApcRoutine, ApcContext, IoStatusBlock, IoControlCode,
// InputBuffer, InputBufferLength, OutputBuffer, OutputBufferLength) -> NTSTATUS (ntdll, documented in
// winternl.h). The connection observer: we read the control code, a plain number, and COUNT a
// connection attempt (a suspected server time source) - every other argument is forwarded untouched and
// never dereferenced, so no undocumented structure of the socket driver is ever parsed here.
pub(crate) type NtDeviceIoControlFileFn = unsafe extern "system" fn(
    HANDLE,
    HANDLE,
    *const c_void,
    *const c_void,
    *mut c_void,
    u32,
    *const c_void,
    u32,
    *mut c_void,
    u32,
) -> i32;
// SetThreadpoolTimer(pti, pftDueTime, msPeriod, msWindowLength) -> VOID, and SetThreadpoolTimerEx ->
// BOOL (kernel32, threadpoolapiset). pftDueTime is a FILETIME* (same 64 bits as SetWaitableTimer's
// LARGE_INTEGER*): positive/zero = absolute, negative = relative, NULL = cancel. ADR-7 class C: due +
// msPeriod + msWindowLength scaled by M, exactly like SetWaitableTimer. pti is opaque (never touched).
pub(crate) type SetTpTimerFn = unsafe extern "system" fn(*mut c_void, *const FILETIME, u32, u32);
pub(crate) type SetTpTimerExFn = unsafe extern "system" fn(*mut c_void, *const FILETIME, u32, u32) -> i32;
// NtCreateUserProcess (ntdll, ADR-3): the funnel under CreateProcessInternalW. Undocumented - the
// 11-param signature is the stable RE community layout (phnt), an assessment not a source (zasady/03
// section 4). We only OBSERVE it (count a direct call, forward every arg untouched), so a wrong field
// never matters - only the arg count and ABI do. ACCESS_MASK/ULONG are 32-bit on x86 and x64 - the rest
// are opaque pointers we never dereference.
pub(crate) type NtcupFn = unsafe extern "system" fn(
    *mut c_void,
    *mut c_void,
    u32,
    u32,
    *mut c_void,
    *mut c_void,
    u32,
    u32,
    *mut c_void,
    *mut c_void,
    *mut c_void,
) -> i32;
pub(crate) type CpwFn = unsafe extern "system" fn(
    *const u16,
    *mut u16,
    *const c_void,
    *const c_void,
    i32,
    u32,
    *const c_void,
    *const u16,
    *const c_void,
    *mut PROCESS_INFORMATION,
) -> i32;
// CreateProcessA: same ABI shape as CreateProcessW, only the string params are ANSI. We
// forward them opaquely (never read them), so u8 pointers are enough.
pub(crate) type CpaFn = unsafe extern "system" fn(
    *const u8,
    *mut u8,
    *const c_void,
    *const c_void,
    i32,
    u32,
    *const c_void,
    *const u8,
    *const c_void,
    *mut PROCESS_INFORMATION,
) -> i32;
// CreateProcessInternalW (kernelbase, undocumented): CreateProcessW with the user token in front and an
// out token at the end. The layout every caller of the export uses, and the one the direct-spawn probe
// has called on both bitnesses since 2026-08: (token, app, cmd, pa, ta, inherit, flags, env, cwd, si, pi,
// new_token).
pub(crate) type CpiwFn = unsafe extern "system" fn(
    HANDLE,
    *const u16,
    *mut u16,
    *const c_void,
    *const c_void,
    i32,
    u32,
    *const c_void,
    *const u16,
    *const c_void,
    *mut PROCESS_INFORMATION,
    *mut HANDLE,
) -> i32;

/// `SetCoalescableTimer` (winuser.h): `SetTimer` with the tolerance after it.
pub(crate) type SetCoalescableTimerFn = unsafe extern "system" fn(*mut c_void, usize, u32, *const c_void, u32) -> usize;
/// `KillTimer` (winuser.h): the window, or null for a timer of the calling thread, and the timer's number.
pub(crate) type KillTimerFn = unsafe extern "system" fn(*mut c_void, usize) -> i32;
/// `IsWindow` (winuser.h). Called by the hook, never detoured.
pub(crate) type IsWindowFn = unsafe extern "system" fn(*mut c_void) -> i32;
/// `TpAllocTimer`, which `CreateThreadpoolTimer` and the timer queues make every timer with: where the timer
/// goes, the callback, its context and the environment.
pub(crate) type TpAllocTimerFn =
    unsafe extern "system" fn(*mut *mut c_void, *const c_void, *const c_void, *const CallbackEnvironment) -> i32;
/// `TpReleaseTimer`, which `CloseThreadpoolTimer` is under another name.
pub(crate) type TpReleaseTimerFn = unsafe extern "system" fn(*mut c_void);
/// `TpReleaseCleanupGroupMembers`, which `CloseThreadpoolCleanupGroupMembers` is under another name: the group,
/// whether to cancel what is pending, and a context for the group's own callback.
pub(crate) type TpReleaseGroupMembersFn = unsafe extern "system" fn(*mut c_void, i32, *mut c_void);

/// The start of `TP_CALLBACK_ENVIRON` (winnt.h), the same in every version of it.
#[repr(C)]
pub(crate) struct CallbackEnvironment {
    pub(crate) version: u32,
    pub(crate) pool: *mut c_void,
    pub(crate) cleanup_group: *mut c_void,
}

/// `NtQueryTimer`: the timer, the class of the question, the answer, its size and the size written. Called by
/// the hook, never detoured.
pub(crate) type NtQueryTimerFn = unsafe extern "system" fn(HANDLE, i32, *mut c_void, u32, *mut u32) -> i32;
/// `NtWaitForMultipleObjects`: how many objects, the objects, whether for all of them or for any, whether the
/// wait is alertable, and the time in the form `NtDelayExecution` takes it. Called by the hook, never detoured.
pub(crate) type NtWaitAnyFn = unsafe extern "system" fn(u32, *const HANDLE, i32, u8, *const i64) -> i32;
/// `NtCancelTimer`, which `CancelWaitableTimer` is: the timer, and where to say whether it stood signalled.
pub(crate) type NtCancelTimerFn = unsafe extern "system" fn(HANDLE, *mut u8) -> i32;
/// `RtlDllShutdownInProgress`. Called by the hook, never detoured.
pub(crate) type ShutdownInProgressFn = unsafe extern "system" fn() -> u8;

pub(crate) static O_GSTAFT: OnceLock<FtFn> = OnceLock::new();
pub(crate) static O_GSTPAFT: OnceLock<FtFn> = OnceLock::new();
pub(crate) static O_GST: OnceLock<StFn> = OnceLock::new();
pub(crate) static O_GLT: OnceLock<StFn> = OnceLock::new();
pub(crate) static O_NTQST: OnceLock<NtqstFn> = OnceLock::new();
pub(crate) static O_NTQSI: OnceLock<NtQsiFn> = OnceLock::new();
pub(crate) static O_GTZI: OnceLock<TziFn> = OnceLock::new();
pub(crate) static O_GDTZI: OnceLock<DtziFn> = OnceLock::new();
pub(crate) static O_GTZIFY: OnceLock<TziForYearFn> = OnceLock::new();
pub(crate) static O_STSL: OnceLock<StslFn> = OnceLock::new();
pub(crate) static O_STSLEX: OnceLock<StslexFn> = OnceLock::new();
pub(crate) static O_FTLFT: OnceLock<FtConvFn> = OnceLock::new();
pub(crate) static O_LFTFT: OnceLock<FtConvFn> = OnceLock::new();
pub(crate) static O_TLTST: OnceLock<StslFn> = OnceLock::new();
pub(crate) static O_TLTSTEX: OnceLock<StslexFn> = OnceLock::new();
pub(crate) static O_TICK: OnceLock<TickFn> = OnceLock::new();
pub(crate) static O_TICK32: OnceLock<Tick32Fn> = OnceLock::new();
// The kernelbase copies of the two tick counts (`ChannelModule::KernelBaseAndKernel32`). Separate
// trampolines, because each detour falls back to the body it replaced.
pub(crate) static O_TICK_KB: OnceLock<TickFn> = OnceLock::new();
pub(crate) static O_TICK32_KB: OnceLock<Tick32Fn> = OnceLock::new();
pub(crate) static O_QUIT: OnceLock<QuitFn> = OnceLock::new();
// The three interrupt-time clocks (R5-F4), hooked under scale_duration.
pub(crate) static O_QIT: OnceLock<InterruptFn> = OnceLock::new();
pub(crate) static O_QITP: OnceLock<InterruptFn> = OnceLock::new();
pub(crate) static O_QUITP: OnceLock<InterruptFn> = OnceLock::new();

pub(crate) static O_SLEEP: OnceLock<SleepFn> = OnceLock::new();
pub(crate) static O_SLEEPEX: OnceLock<SleepExFn> = OnceLock::new();
pub(crate) static O_NTDELAY: OnceLock<NtDelayFn> = OnceLock::new();
pub(crate) static O_WFSO: OnceLock<WfsoFn> = OnceLock::new();
pub(crate) static O_WFSOEX: OnceLock<WfsoexFn> = OnceLock::new();
pub(crate) static O_WFMO: OnceLock<WfmoFn> = OnceLock::new();
pub(crate) static O_WFMOEX: OnceLock<WfmoexFn> = OnceLock::new();
pub(crate) static O_SOAW: OnceLock<SoawFn> = OnceLock::new();
pub(crate) static O_MWFMO: OnceLock<MwfmoFn> = OnceLock::new();
pub(crate) static O_MWFMOEX: OnceLock<MwfmoexFn> = OnceLock::new();
pub(crate) static O_SCVSRW: OnceLock<ScvsrwFn> = OnceLock::new();
pub(crate) static O_SCVCS: OnceLock<ScvcsFn> = OnceLock::new();
pub(crate) static O_WOA: OnceLock<WoaFn> = OnceLock::new();
pub(crate) static O_WSAWFME: OnceLock<WsawfmeFn> = OnceLock::new();
pub(crate) static O_GQCS: OnceLock<GqcsFn> = OnceLock::new();
pub(crate) static O_GQCSEX: OnceLock<GqcsexFn> = OnceLock::new();
pub(crate) static O_SWT: OnceLock<SwtFn> = OnceLock::new();
pub(crate) static O_SWTEX: OnceLock<SwtexFn> = OnceLock::new();
pub(crate) static O_SETTIMER: OnceLock<SetTimerFn> = OnceLock::new();
pub(crate) static O_TIMESETEVENT: OnceLock<TimeSetEventFn> = OnceLock::new();
pub(crate) static O_TIMEGETTIME: OnceLock<TimeGetTimeFn> = OnceLock::new();
pub(crate) static O_TPTIMER: OnceLock<SetTpTimerFn> = OnceLock::new();
pub(crate) static O_TPTIMEREX: OnceLock<SetTpTimerExFn> = OnceLock::new();
pub(crate) static O_SETCTIMER: OnceLock<SetCoalescableTimerFn> = OnceLock::new();
// No channels: the hook hears through these that a timer it remembers is no more (ADR-36).
pub(crate) static O_KILLTIMER: OnceLock<KillTimerFn> = OnceLock::new();
pub(crate) static O_NTCANCEL: OnceLock<NtCancelTimerFn> = OnceLock::new();
pub(crate) static O_TPALLOC: OnceLock<TpAllocTimerFn> = OnceLock::new();
pub(crate) static O_TPRELEASE: OnceLock<TpReleaseTimerFn> = OnceLock::new();
pub(crate) static O_TPGROUP: OnceLock<TpReleaseGroupMembersFn> = OnceLock::new();
pub(crate) static O_NTCUP: OnceLock<NtcupFn> = OnceLock::new();
pub(crate) static O_NTDIOCF: OnceLock<NtDeviceIoControlFileFn> = OnceLock::new();

pub(crate) static O_CPW: OnceLock<CpwFn> = OnceLock::new();
pub(crate) static O_CPA: OnceLock<CpaFn> = OnceLock::new();
pub(crate) static O_CPIW: OnceLock<CpiwFn> = OnceLock::new();

// RtlExitUserProcess (ntdll), which kernel32's ExitProcess goes to: it ends the other threads, tells the
// libraries the process detaches, and never returns.
pub(crate) type ExitFn = unsafe extern "system" fn(u32) -> !;
pub(crate) static O_EXIT: OnceLock<ExitFn> = OnceLock::new();

pub(crate) type QpcFn = unsafe extern "system" fn(*mut i64) -> i32;
pub(crate) static O_QPC: OnceLock<QpcFn> = OnceLock::new();

/// `DXGI_FRAME_STATISTICS`, declared here so that the hook needs no Direct3D of its own. `sync_qpc_time` is the
/// one field a session answers for.
#[repr(C)]
pub(crate) struct FrameStatistics {
    pub(crate) present_count: u32,
    pub(crate) present_refresh_count: u32,
    pub(crate) sync_refresh_count: u32,
    pub(crate) sync_qpc_time: i64,
    pub(crate) sync_gpu_time: i64,
}

/// `IDXGISwapChain::GetFrameStatistics`: the swap chain, and where the answer goes.
pub(crate) type FrameStatsFn = unsafe extern "system" fn(*mut c_void, *mut FrameStatistics) -> i32;
pub(crate) static O_FRAME_STATS: OnceLock<FrameStatsFn> = OnceLock::new();

/// `NtQueueApcThread` as ntdll exports it: the thread, the routine, and the three arguments the dispatcher
/// passes to the routine. Called by the hook, never detoured.
pub(crate) type NtQueueApcFn = unsafe extern "system" fn(HANDLE, *const c_void, *const c_void, *const c_void, *const c_void) -> i32;

/// What a native detour (`Nt*`) answers when it is entered before its trampoline is set, which no path
/// leads to. A negative NTSTATUS is a failure, so a caller does not take a process that was never
/// created, or a time that was never written, for a success.
pub(crate) const STATUS_UNSUCCESSFUL: i32 = 0xC000_0001u32 as i32;
