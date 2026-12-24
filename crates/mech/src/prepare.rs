//! Preparing a session: the control block made or taken over, the target started suspended, the hook
//! loaded into it, and the first look at what it covers.

use std::path::Path;
use std::time::Instant;

use chrono_core::{Coverage, SessionSpec};
use chrono_ctl::frame_stats::FrameStatsSite;
use chrono_ctl::{cov_at, exit_began_in_window, find_pid_slot, qpc_span_ms, read_exit_began, read_installed, Cov};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::System::Threading::{WaitForSingleObject, CREATE_SUSPENDED};

use crate::block::{take_block, write_session, Reclaimed};
use crate::change_events::ChangeEvents;
use crate::clocks::{qpc_frequency, qpc_now};
use crate::coverage::gather_coverage;
use crate::engine::EngineAsk;
use crate::failure::PrepareError;
use crate::frame_stats::frame_stats_site;
use crate::identity::image_path_of;
use crate::inject::inject;
use crate::launch::{create_in_job, launch_line, to_wide, JobOrWhy, Target};
use crate::lock::take_session_lock;
use crate::machine::bitness_mismatch;
use crate::session::{Session, SessionStart};
use crate::{held, zone_name};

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

/// Window after resume within which a target exit is read as a single-instance vanish
/// (ADR-4). Reuses the coverage sample window, so a healthy target pays no extra wait.
const GUARD_MS: u32 = 300;

/// How long the core waits, after the guard window, for a target whose hook marked the start of its exit
/// inside the window (ADR-4, `Cov.exit_began_qpc`). A display driver's process-exit callback held exiting
/// processes in the kernel for up to 2.6 s (measured 2026-11-12), and the target counts as gone in the
/// window only once it is really gone. Paid only by such a target: one that runs on was never marked.
const EXIT_GRACE_MS: u32 = 3_000;

/// Prepare and start a session on `target` using `spec`, injecting `hook_dll`. `engine` is what the session
/// asks of a WebView2 browser the target or anything it starts brings up (ADR-33).
pub fn prepare(spec: &SessionSpec, target: &Target, engine: EngineAsk, hook_dll: &Path) -> Result<Prepared, PrepareError> {
    // The session gate, not the plain conversion: a zone the hook's local channels cannot carry, or an
    // instant outside the clock's range, is refused here as well as by the caller (R4-S7, R4-S9). The
    // zone comes back from the same check, so there is no default left to fall back on.
    let (a_fake, tz_bias) = chrono_core::session_instant(&spec.moment).map_err(PrepareError::Moment)?;
    let zone = zone_name::SessionZoneName::choose(tz_bias, a_fake);
    let dll_wide = to_wide(&hook_dll.to_string_lossy());
    // Before the lock and the control block, so a target that cannot be given its command line leaves
    // nothing behind to undo.
    let (app, cmdline) = launch_line(target).map_err(PrepareError::Launch)?;
    // Asked for by a session that scales the counter, and by no other: it loads the graphics libraries.
    let frame_stats = if spec.scale_qpc { frame_stats_site() } else { FrameStatsSite::default() };

    unsafe {
        // The session lock, before anything shared is touched. Everything below - the decision to
        // reclaim, the zeroing, the anchor writes - happens under it, so no second core can observe
        // a half-initialized session and mistake it for an orphan.
        let lock = take_session_lock()?;

        let (control, reclaimed) = take_block()?;
        let ctl = control.ctl();
        let changes = ChangeEvents::make();
        let started = write_session(ctl, spec, a_fake, tz_bias, &zone, engine, frame_stats);

        // Launch SUSPENDED so the hook lands before the entry point (the target's own main thread still
        // starts the process first, with its imports' start-up code, R4-N20, ADR-25), and in a job that ends the
        // target with this core until it runs (R4-S1). A core that died while the target was still
        // suspended - killed by the window after its patience ran out, Ctrl+C, a crash - left it
        // suspended for good, holding its executable and the hook library open. Its children stay out
        // of the job.
        let (pi, start_job) = create_in_job(&app, &cmdline, target, CREATE_SUSPENDED, true).map_err(PrepareError::Launch)?;
        // Until it runs, every way out ends it, closes its handles and drops its job (R5-A6, H-2).
        let suspended = held::SuspendedTarget::new(pi, start_job);

        // Refuse a target this core cannot reach, before trying (R2-S1). The process exists but is
        // still suspended - it has not run an instruction - so ending it here costs the tester
        // nothing and leaves no half-started application behind.
        if let Some((target_bits, core_bits)) = bitness_mismatch(suspended.process()) {
            return Err(PrepareError::BitnessMismatch(target_bits, core_bits));
        }

        // Let the target's main thread start the process and park before its entry point, then inject
        // the hook (ADR-25). A failed injection leaves it UNHOOKED and short of its entry point, and it is
        // ended on the way out (H-2): letting it go on - the old "let it die naturally" - would run an
        // unhooked process to completion reading REAL time, a silent orphan the caller never asked to run,
        // and hand back a "session" that substituted nothing. The view goes too (M-2).
        let parking = inject(suspended.process(), suspended.thread(), &dll_wide, (ctl, suspended.pid()))?;

        // Find the parent's OWN coverage slot (it published its pid in DllMain, before the release, so
        // this is deterministic). If the hook could not claim a slot (best-effort failure in the target),
        // report no coverage rather than guessing - honest.
        let parent_pid = suspended.pid();
        let parent_slot = find_pid_slot(ctl, parent_pid, None);
        let parent = parent_slot.map(|slot| cov_at(ctl, slot));

        // The program's path, read while it is held before its entry point. Once it has ended the system no
        // longer says (measured 2026-11-12: `QueryFullProcessImageNameW` fails with error 31 on a process
        // that has exited, its handle still open), and a launcher gone inside the window still heads a
        // session that looks for copies of it (ADR-4, ADR-16).
        let root_image = image_path_of(suspended.process());

        // Let the program go on to its entry point, then wait up to the guard window. WaitForSingleObject
        // returns early if the target exits - the single-instance vanish signal (ADR-4). The
        // install bits are already set in DllMain, so without this a target that
        // vanished right after injection would look like a false "works".
        let released_at = Instant::now();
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
        let (coverage, vanished_lived_ms) = watch_guard_window(pi.hProcess, parent, (released_at, released_qpc), spec);

        // Hand back a live session. We keep the control section mapped and the process handle
        // open - only the thread handle is released here. Session::end releases the rest - the
        // target's own mapped view keeps the control section alive regardless.
        let _ = CloseHandle(pi.hThread);
        let session = Session::begin(SessionStart {
            pid: parent_pid,
            parent_slot,
            control,
            hprocess: pi.hProcess,
            start_real: started.real,
            sleep_bias0: started.sleep_bias,
            tz_bias,
            zone,
            scale_duration: spec.scale_duration,
            scale_qpc: spec.scale_qpc,
            root_image,
            changes,
            lock,
        });
        Ok(Prepared { coverage, session, vanished_lived_ms, reclaimed, start_job_note })
    }
}

/// Watch a target that has just been let go through the guard window: its coverage at the end of the window,
/// and how long it lived in milliseconds when it ended inside it (ADR-4). `parent` is its own slot, `released`
/// the moment it was let go, on both clocks.
///
/// # Safety
/// `hprocess` must be the target's process handle, and the slot must be a live one.
unsafe fn watch_guard_window(
    hprocess: HANDLE,
    parent: Option<*const Cov>,
    (released_at, released_qpc): (Instant, i64),
    spec: &SessionSpec,
) -> (Coverage, Option<u64>) { unsafe {
    let waited = WaitForSingleObject(hprocess, GUARD_MS);
    let window_end_qpc = qpc_now();
    // The channels as they stand at the end of the window: one whose library the application loaded meanwhile
    // has been added since it was let go.
    let coverage = parent.map_or_else(Coverage::default, |cov| {
        gather_coverage(cov, read_installed(cov), spec.scale_duration, spec.scale_qpc)
    });
    if waited != WAIT_TIMEOUT {
        return (coverage, Some(released_at.elapsed().as_millis() as u64));
    }
    // A target still there at the end of the window may only be held in its exit: its hook marked the
    // start of the exit, and a display driver's exit callback holds the process in the kernel (measured
    // up to 2.6 s). A mark inside the window counts once the process is really gone, and the time it
    // lived runs to the mark - the end of its own work (ADR-4, 2026-11-12).
    let lived_ms = parent
        .and_then(|cov| exit_began_in_window(read_exit_began(cov), released_qpc, window_end_qpc))
        .filter(|_| WaitForSingleObject(hprocess, EXIT_GRACE_MS) == WAIT_OBJECT_0)
        .map(|mark| qpc_span_ms(released_qpc, mark, qpc_frequency()));
    (coverage, lived_ms)
}}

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
        let target = Target { path: &path, args: &args, cwd: None, env: &[], stdio: TargetStdio::Discarded, script: Default::default() };
        let child = launch_plain(&target).expect("cmd.exe launches");
        let beside_args = ["-n".to_string(), "30".into(), "127.0.0.1".into()];
        let beside_target =
            Target { path: &ping, args: &beside_args, cwd: None, env: &[], stdio: TargetStdio::Discarded, script: Default::default() };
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
}
