//! Preparing a session: the control block made or taken over, the target started suspended, the hook
//! loaded into it, and the first look at what it covers.

use std::ffi::c_void;
use std::path::Path;
use std::time::Instant;

use chrono_core::{Coverage, SessionSpec, TimeMode};
use chrono_ctl::{
    cov_at, CTL_LAYOUT_VERSION, CTL_MAGIC, ctl_size, exit_began_in_window, find_pid_slot, FullAnchor,
    qpc_span_ms, read_ended, read_exit_began, read_installed, write_anchor_full,
    write_core_created, write_core_pid, write_header, write_scale_dur, write_scale_qpc, write_tz_bias,
    write_zone_name,
};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_ALL_ACCESS, MapViewOfFile, MEMORY_BASIC_INFORMATION, PAGE_READWRITE,
    VirtualQuery,
};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::{
    CREATE_SUSPENDED, GetCurrentProcess, GetCurrentProcessId, WaitForSingleObject,
};

use crate::{held, zone_name};
use crate::clocks::{qpc_frequency, qpc_now, quitp_now, sleep_bias_now};
use crate::coverage::gather_coverage;
use crate::failure::{win32_detail, PrepareError};
use crate::identity::{image_path_of, process_created};
use crate::inject::inject;
use crate::launch::{create_in_job, JobOrWhy, launch_line, Target, to_wide};
use crate::lock::take_session_lock;
use crate::machine::bitness_mismatch;
use crate::session::{Session, SessionStart};

/// The outcome of `prepare`: the parent's audit coverage plus the live session.
pub struct Prepared {
    /// The PARENT process's coverage (its pid is `session.pid`), each covered channel
    /// with a live call count sampled shortly after resume. Children that join later
    /// (ADR-3) are reported separately via `Session::poll_new_coverage`, each with its
    /// OWN pid and counts - never summed into this one.
    pub coverage: Coverage,
    /// The running session: read its clocks, poll child coverage, check the target, end it.
    pub session: Session,
    /// Set when the target exited within the guard window right after injection - a
    /// suspected single-instance vanish (ADR-4). Carries how long it lived, in ms.
    pub vanished_lived_ms: Option<u64>,
    /// Whether a previous session's control block was still there and was taken over, and how that
    /// session had ended. The caller surfaces this so the takeover is not silent.
    pub reclaimed: Reclaimed,
    /// What went wrong with the job the target was started in (R4-S1), for the caller to say. `None`
    /// on every ordinary launch.
    pub start_job_note: Option<String>,
}

/// What `prepare` found under the control block's name before it started.
///
/// A block survives its core for as long as any process of the session keeps it mapped. It used to be
/// reported as "a previous core had died" whatever had happened, which was false after every session
/// that ended in order with its application still running (R4-W2, measured in `tools/probes/r4-6`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reclaimed {
    /// Nothing survived: this session made a fresh block.
    Nothing,
    /// The previous session had ended in order, and a process of it still held the block - an
    /// application that session left running, on the real clock since its end (ADR-14).
    EndedSession,
    /// The previous core died without ending its session.
    DeadCore,
}

/// Window after resume within which a target exit is read as a single-instance vanish
/// (ADR-4). Reuses the coverage sample window, so a healthy target pays no extra wait.
const GUARD_MS: u32 = 300;

/// How long the core waits, after the guard window, for a target whose hook marked the start of its exit
/// inside the window (ADR-4, `Cov.exit_began_qpc`). A display driver's process-exit callback held exiting
/// processes in the kernel for up to 2.6 s (measured 2026-11-12), and the target counts as gone in the
/// window only once it is really gone. Paid only by such a target: one that runs on was never marked.
const EXIT_GRACE_MS: u32 = 3_000;

/// What a control block found under the session's name turned out to be (R5-D3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HeldBlock {
    /// Written by this build: an orphan to reclaim.
    Ours,
    /// Written by another version of this tool - another layout, or another size - and still held by a
    /// process that version started.
    OtherVersion,
    /// Not written by this tool at all.
    Foreign,
}

/// Read a surviving block from what can be read of any view, whatever its size: the bytes mapped, and
/// the magic and layout at its start (the first page is always mapped, so both are there to read).
fn held_block(mapped: usize, magic: u64, layout: u32) -> HeldBlock {
    if magic != CTL_MAGIC {
        HeldBlock::Foreign
    } else if layout != CTL_LAYOUT_VERSION || mapped < ctl_size() {
        HeldBlock::OtherVersion
    } else {
        HeldBlock::Ours
    }
}

/// How many bytes the view at `view` maps, as one region of pages, or 0 when the system will not say.
fn mapped_size(view: *const c_void) -> usize {
    let mut info = MEMORY_BASIC_INFORMATION::default();
    // SAFETY: a query about an address, which reads nothing at it.
    let n = unsafe { VirtualQuery(Some(view), &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) };
    if n == 0 { 0 } else { info.RegionSize }
}

/// Prepare and start a session on `target` using `spec`, injecting `hook_dll`.
pub fn prepare(spec: &SessionSpec, target: &Target, hook_dll: &Path) -> Result<Prepared, PrepareError> {
    // The session gate, not the plain conversion: a zone the hook's local channels cannot carry, or an
    // instant outside the clock's range, is refused here as well as by the caller (R4-S7, R4-S9). The
    // zone comes back from the same check, so there is no default left to fall back on.
    let (a_fake, tz_bias) = chrono_core::session_instant(&spec.moment).map_err(PrepareError::Moment)?;
    let zone = zone_name::SessionZoneName::choose(tz_bias, a_fake);
    let multiplier = match spec.mode {
        TimeMode::Flow => 1,
        TimeMode::Frozen => 0, // M = 0 holds the wall clock at a_fake
        TimeMode::Multiplier(m) => m,
    };
    let dll_wide = to_wide(&hook_dll.to_string_lossy());
    // Before the lock and the control block, so a target that cannot be given its command line leaves
    // nothing behind to undo.
    let (app, cmdline) = launch_line(target).map_err(PrepareError::Launch)?;

    unsafe {
        // 0. Session lock, before anything shared is touched. Everything below - the decision to
        // reclaim, the zeroing, the anchor writes - happens under it, so no second core can observe
        // a half-initialized session and mistake it for an orphan.
        let lock = take_session_lock()?;

        // 1. Session control memory. CreateFileMapping zero-initializes it.
        let hmap = CreateFileMappingW(
            INVALID_HANDLE_VALUE,
            None,
            PAGE_READWRITE,
            0,
            ctl_size() as u32,
            windows::core::PCWSTR(chrono_ctl::CTL_SECTION_NAME_W.as_ptr()),
        )
        .map_err(|e| PrepareError::Control(win32_detail("CreateFileMappingW", &e)))?;
        // The section name is fixed, so it may survive a prior session. GetLastError right after the
        // create says whether it pre-existed - read it before anything else can reset it.
        let already_existed = GetLastError() == ERROR_ALREADY_EXISTS;
        // The whole section, whatever its size (R5-D3). A section that survived from another version of
        // the tool keeps the size that version gave it, and a view of this build's size used to fail on
        // a smaller one as a bare "MapViewOfFile returned null", before anything could say whose it was.
        let view = MapViewOfFile(hmap, FILE_MAP_ALL_ACCESS, 0, 0, 0);
        if view.Value.is_null() {
            let failed = windows::core::Error::from_thread();
            let _ = CloseHandle(hmap);
            return Err(PrepareError::Control(win32_detail("MapViewOfFile", &failed)));
        }
        // From here every way out releases the view and the mapping on its own (R5-A6).
        let control = held::ControlView::new(hmap, view);
        let ctl = control.ctl();

        // A surviving section can only be an orphan here: we hold the session lock, so no live core
        // owns it - it was left by a killed core whose target self-detached to real time, or by one
        // that exited while the target still held the mapping alive. Reclaim it by zeroing the whole
        // block so no stale PID registry or anchor leaks into the new session. The refusal for a real
        // second session happened at the lock, not here - reading `core_pid` to decide would race
        // with a core that has not written it yet.
        let mut reclaimed = Reclaimed::Nothing;
        if already_existed {
            // ...but "surviving" is not the same as "ours". The name is fixed and any process in
            // this session can create it, so a section already sitting on it was zeroed and used as
            // if we had made it - handing whoever made it a mapping of the session's anchor and its
            // coverage counters for the whole run. The audit is evidence (untouchable rule 4) and
            // the anchor decides what the target sees (rule 2) - neither may come from a block we
            // cannot recognise. A section the OS just created is zero-filled, so a bare name-squat
            // fails this, and so does a block written by a build with a different layout - which is
            // told apart, because it has an ordinary cause and an ordinary cure (R5-D3).
            let magic = std::ptr::read_volatile(std::ptr::addr_of!((*ctl).magic));
            let layout = std::ptr::read_volatile(std::ptr::addr_of!((*ctl).layout));
            match held_block(mapped_size(view.Value), magic, layout) {
                HeldBlock::Ours => {}
                HeldBlock::OtherVersion => {
                    return Err(PrepareError::Control(
                        "the session control block is held by a process started by another version of \
                         Chrono Mock - close the applications that version started, then try again"
                            .into(),
                    ));
                }
                HeldBlock::Foreign => {
                    return Err(PrepareError::Control(
                        "the session control block is held by something that is not this tool - \
                         refusing to reuse it"
                            .into(),
                    ));
                }
            }
            // Read BEFORE the zeroing, which is what makes it the previous session's answer.
            reclaimed = if read_ended(ctl) { Reclaimed::EndedSession } else { Reclaimed::DeadCore };
            std::ptr::write_bytes(ctl as *mut u8, 0, ctl_size());
        }
        // Stamped before the anchor, so anything that outlives this core is recognisable as ours.
        write_header(ctl);

        let start_real = quitp_now();
        let sleep_bias0 = sleep_bias_now();
        // Initialize the duration anchor from the REAL clock (the core is not hooked, so GetTickCount64 and
        // QUIT are genuine). The fake-QUIT base and the real base both start at `start_real`, and the tick
        // count is that QUIT in milliseconds plus an offset chosen so it starts at the real GetTickCount64
        // (R4/10a, F4) - a target's tick count starts near the real uptime. The axis is re-anchored on
        // every set_multiplier so it never rewinds (H-1). Written in the wall anchor's seqlock. The QPC
        // axis (ADR-2 reversal, opt-in) starts fake == real at the current QPC, so elapsed begins at 0.
        let dur_tick_offset = (GetTickCount64() as i64).saturating_sub(start_real.div_euclid(10_000));
        let start_qpc = qpc_now();
        write_anchor_full(
            ctl,
            &FullAnchor {
                a_fake,
                a_real: start_real,
                multiplier,
                dur_tick_offset,
                dur_quit_c0: start_real,
                dur_q0: start_real,
                dur_qpc_c0: start_qpc,
                dur_qpc_q0: start_qpc,
            },
        );
        write_tz_bias(ctl, tz_bias);
        write_zone_name(ctl, zone.index());
        write_scale_dur(ctl, spec.scale_duration);
        write_scale_qpc(ctl, spec.scale_qpc);
        // The pair that names this session (R4-W2), the pid LAST. Reading our own creation time cannot
        // realistically fail, and if it did the 0 would make every hook refuse to join rather than join
        // a session it cannot tell from another - the target's injection then fails, loudly.
        write_core_created(ctl, process_created(GetCurrentProcess()).unwrap_or(0));
        write_core_pid(ctl, GetCurrentProcessId());

        // 2. Launch SUSPENDED so the hook lands before the entry point (the target's own main thread still
        // starts the process first, with its imports' start-up code, R4-N20, ADR-25), and in a job that ends the
        // target with this core until it runs (R4-S1). A core that died while the target was still
        // suspended - killed by the window after its patience ran out, Ctrl+C, a crash - left it
        // suspended for good, holding its executable and the hook library open. Its children stay out
        // of the job.
        let (pi, start_job) = create_in_job(&app, &cmdline, target, CREATE_SUSPENDED, true).map_err(PrepareError::Launch)?;
        // Until it runs, every way out ends it, closes its handles and drops its job (R5-A6, H-2).
        let suspended = held::SuspendedTarget::new(pi, start_job);

        // 2a. Refuse a target this core cannot reach, before trying (R2-S1). The process exists but is
        // still suspended - it has not run an instruction - so ending it here costs the tester
        // nothing and leaves no half-started application behind.
        if let Some((target_bits, core_bits)) = bitness_mismatch(suspended.process()) {
            return Err(PrepareError::BitnessMismatch(target_bits, core_bits));
        }

        // 3. Let the target's main thread start the process and park before its entry point, then inject
        // the hook (ADR-25). A failed injection leaves it UNHOOKED and short of its entry point, and it is
        // ended on the way out (H-2): letting it go on - the old "let it die naturally" - would run an
        // unhooked process to completion reading REAL time, a silent orphan the caller never asked to run,
        // and hand back a "session" that substituted nothing. The view goes too (M-2).
        let parking = inject(suspended.process(), suspended.thread(), &dll_wide, (ctl, suspended.pid()))?;

        // 4. Find the parent's OWN coverage slot (it published its pid in DllMain, before the release, so
        // this is deterministic) and read the install bitmask. If the hook could not claim a slot
        // (best-effort failure in the target), report no coverage rather than guessing - honest.
        let parent_pid = suspended.pid();
        let parent_slot = find_pid_slot(ctl, parent_pid, None);
        let installed = match parent_slot {
            Some(slot) => read_installed(cov_at(ctl, slot)),
            None => 0,
        };

        // The program's path, read while it is held before its entry point. Once it has ended the system no
        // longer says (measured 2026-11-12: `QueryFullProcessImageNameW` fails with error 31 on a process
        // that has exited, its handle still open), and a launcher gone inside the window still heads a
        // session that looks for copies of it (ADR-4, ADR-16).
        let root_image = image_path_of(suspended.process());

        // 5. Let the program go on to its entry point, then wait up to the guard window. WaitForSingleObject
        // returns early if the target exits - the single-instance vanish signal (ADR-4). The
        // install bits are already set in DllMain, so without this a target that
        // vanished right after injection would look like a false "works".
        let t0 = Instant::now();
        let released_qpc = qpc_now();
        // A failed release would leave the target PARKED forever while WaitForSingleObject below reads it as
        // "still alive/healthy" (M-3) - a frozen process handed back as a running session that never does
        // anything. It is ended on the way out instead, loudly (the hook's mapped section dies with it).
        parking
            .release()
            .map_err(|e| PrepareError::Inject(format!("{e} - the target was held before its entry point and not let go")))?;
        // It runs now, so the job lets go of it before the guard window: from here a core that dies
        // leaves the application running, as ADR-14 promises.
        let (pi, start_job) = suspended.into_running();
        let start_job_note = let_go_of(start_job);
        let waited = WaitForSingleObject(pi.hProcess, GUARD_MS);
        let window_end_qpc = qpc_now();
        let coverage = match parent_slot {
            Some(slot) => {
                gather_coverage(cov_at(ctl, slot), installed, spec.scale_duration, spec.scale_qpc)
            }
            None => Coverage::default(),
        };
        // A target still there at the end of the window may only be held in its exit: its hook marked the
        // start of the exit, and a display driver's exit callback holds the process in the kernel (measured
        // up to 2.6 s). A mark inside the window counts once the process is really gone, and the time it
        // lived runs to the mark - the end of its own work (ADR-4, 2026-11-12).
        let vanished_lived_ms = if waited == WAIT_TIMEOUT {
            parent_slot
                .and_then(|slot| exit_began_in_window(read_exit_began(cov_at(ctl, slot)), released_qpc, window_end_qpc))
                .filter(|_| WaitForSingleObject(pi.hProcess, EXIT_GRACE_MS) == WAIT_OBJECT_0)
                .map(|mark| qpc_span_ms(released_qpc, mark, qpc_frequency()))
        } else {
            Some(t0.elapsed().as_millis() as u64)
        };

        // 6. Hand back a live session. We keep the control section mapped and the process handle
        // open - only the thread handle is released here. Session::end releases the rest - the
        // target's own mapped view keeps the control section alive regardless.
        let _ = CloseHandle(pi.hThread);
        let session = Session::begin(SessionStart {
            pid: parent_pid,
            parent_slot,
            control,
            hprocess: pi.hProcess,
            start_real,
            sleep_bias0,
            tz_bias,
            zone,
            scale_duration: spec.scale_duration,
            scale_qpc: spec.scale_qpc,
            root_image,
            lock,
        });
        Ok(Prepared { coverage, session, vanished_lived_ms, reclaimed, start_job_note })
    }
}

/// Let the start-up job go of a target that runs (R4-S1), and say what the caller has to know when it
/// could not: the target started outside a job, or it could not be let out of it and ends with this
/// core. Such a job is kept open rather than closed, because closing it would end the application now.
fn let_go_of(job: JobOrWhy) -> Option<String> {
    match job {
        Ok(job) => match job.let_go() {
            Ok(()) => None,
            Err((held, why)) => {
                std::mem::forget(held);
                Some(format!(
                    "the application could not be let out of the job it started in ({why}), so it closes when this core exits"
                ))
            }
        },
        Err(why) => Some(format!(
            "the application started outside a job ({why}) - had this core stopped before it ran, it would have been left suspended"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::process_is_alive;
    use crate::identity::tests::gone_soon;
    use crate::launch::launch_plain;
    use crate::{ending, tree, TargetStdio};

    /// R4-S5: a refusal ends the family, not the launched process alone. A live tree started without the
    /// hook stands in for it - `cmd.exe` and the `PING.EXE` it started - so the family can only be found
    /// the way a process the hook never saw is found, through the process list. A process started beside
    /// it, by the same parent, has to survive: it names this test process as its parent, as the tree's
    /// root does, and ending it would be ending somebody else's work.
    #[test]
    fn a_refused_family_ends_with_what_it_started_and_nothing_beside_it() {
        let system_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
        let path = format!(r"{system_root}\System32\cmd.exe");
        let ping = format!(r"{system_root}\System32\PING.EXE");
        let args = ["/c".to_string(), ping.clone(), "-n".into(), "30".into(), "127.0.0.1".into()];
        let target = Target { path: &path, args: &args, cwd: None, env: &[], stdio: TargetStdio::Discarded };
        let child = launch_plain(&target).expect("cmd.exe launches");
        let beside_args = ["-n".to_string(), "30".into(), "127.0.0.1".into()];
        let beside_target =
            Target { path: &ping, args: &beside_args, cwd: None, env: &[], stdio: TargetStdio::Discarded };
        let beside = launch_plain(&beside_target).expect("ping launches");

        let Some(grandchild) = tree::tests::started_by(child.pid, "PING.EXE") else {
            panic!("cmd.exe did not start ping within five seconds");
        };
        // The list shows a process from the moment its object exists, before its creator has let its
        // first thread run. Ending the creator in that stretch makes the system end the half-made child
        // too (exit status 0xC000010A, measured), so ending the root alone passed this test now and then.
        // A second later the child runs on its own, and only what ends it on purpose can end it.
        std::thread::sleep(std::time::Duration::from_secs(1));
        assert!(process_is_alive(grandchild), "ping ended on its own before the family was ended");

        let end = ending::end_family(child.handle, child.pid, &[], &[]);
        assert!(end.incomplete.is_none(), "{:?}", end.incomplete);
        assert!(end.left_running.is_empty(), "the refusal left these running: {:?}", end.left_running);
        assert!(gone_soon(child.pid), "the launched process was not ended");
        assert!(gone_soon(grandchild), "the process it started was not ended");
        assert!(beside.is_alive(), "a process beside the family was ended");
    }

    /// A block left by another version is told from a foreign one, whatever size it was mapped at (R5-D3).
    /// A smaller old block used to fail before its header could be read, as a bare "MapViewOfFile
    /// returned null".
    #[test]
    fn a_block_of_another_version_is_told_from_a_foreign_one() {
        use super::{held_block, HeldBlock};
        let full = chrono_ctl::ctl_size();
        assert_eq!(held_block(full, chrono_ctl::CTL_MAGIC, chrono_ctl::CTL_LAYOUT_VERSION), HeldBlock::Ours);
        assert_eq!(held_block(full, chrono_ctl::CTL_MAGIC, chrono_ctl::CTL_LAYOUT_VERSION - 1), HeldBlock::OtherVersion);
        assert_eq!(held_block(full / 16, chrono_ctl::CTL_MAGIC, chrono_ctl::CTL_LAYOUT_VERSION), HeldBlock::OtherVersion);
        assert_eq!(held_block(full, 0, chrono_ctl::CTL_LAYOUT_VERSION), HeldBlock::Foreign);
        assert_eq!(held_block(4096, chrono_ctl::CTL_MAGIC ^ 1, 11), HeldBlock::Foreign);
    }
}
