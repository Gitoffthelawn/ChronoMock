//! A live session: the two clocks it reports, the speed and the jumps, what each process of the family
//! covered, whether anything of the family still runs, and its end.

use std::collections::HashSet;
use std::ffi::c_void;

use chrono_core::Coverage;
use chrono_ctl::{
    cov_at, Ctl, find_pid_slot, mark_ended, MAX_COV_PIDS, read_anchor, read_created, read_dur,
    read_engine_given_switches, read_installed, read_pid, read_pid_count, read_subsystem, read_timers_left_behind,
    read_uncovered_child, read_uncovered_children_count, rebase, SUBSYSTEM_CONSOLE, write_anchor,
};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_TIMEOUT};
use windows::Win32::System::Memory::{MEMORY_MAPPED_VIEW_ADDRESS, UnmapViewOfFile};
use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};

use crate::{ending, family, handoff, tree, zone_name};
use crate::change_events::ChangeEvents;
use crate::clocks::{qpc_now, quitp_now, real_system_filetime, sleep_bias_now};
use crate::coverage::{gather_coverage, only_console, uncovered_from_attempts};
use crate::ending::FamilyEnd;
use crate::family::FamilyMember;
use crate::handoff::RunningCopy;
use crate::held::ControlView;
use crate::identity::{describe_process, process_created, UncoveredChild};
use crate::lock::SessionLock;
use crate::outside::{ApplicationFolders, OutsideStarts};

/// A live, running session. Keeps the control memory mapped and the target handle
/// open so the core can read state (and later re-anchor) until the session ends.
pub struct Session {
    pub pid: u32,
    ctl_addr: usize,
    hmap: HANDLE,
    hprocess: HANDLE,
    /// The real (QUIT) anchor captured at session start, so real elapsed stays measured from the start
    /// even after a later re-anchor. The fake side no longer has a matching field: it is integrated
    /// below rather than read off the wall anchor, which is what a jump used to corrupt.
    start_real: i64,
    /// Fake time elapsed BEFORE the current rate segment, in 100 ns ticks, plus the real instant that
    /// segment began. Together they make "how much fake time this session has run" an integral of the
    /// rate over real time - which is what the phrase means, and what the CDP clock already computed.
    /// Reading it off the wall anchor instead made a backward jump report NEGATIVE elapsed (the anchor
    /// moves, the start does not), and that number goes into `ended`, the session report and the
    /// exported evidence. A jump deliberately does not touch these: it moves the wall, it does not
    /// unspend time already spent.
    fake_elapsed_before: std::cell::Cell<i64>,
    rate_segment_real0: std::cell::Cell<i64>,
    /// The sleep bias when the session started (100 ns), so `state` can say how long the machine has
    /// slept since (R5-P1).
    sleep_bias0: i64,
    tz_bias: i32,
    /// The key name the zone is handed out under, and whether a jump has left the period it holds in
    /// (ADR-26).
    zone: zone_name::SessionZoneName,
    /// The duration axis is opt-in - coverage gathering needs it to know whether the
    /// Duration channels are expected.
    scale_duration: bool,
    /// The QPC axis is a SEPARATE opt-in from the duration axis, so coverage gathering needs its own
    /// flag to know whether the QueryPerformanceCounter channel is expected (R2-S3).
    scale_qpc: bool,
    /// Which registry slots have already been reported, so `poll_new_coverage` emits each process
    /// exactly once. Indexed by SLOT, not by pid: Windows recycles pids, and two processes in one
    /// session can carry the same one - keyed by pid, the second would have been silently swallowed
    /// as a duplicate. The coverage itself needs no bookkeeping here, since it lives in the control
    /// block this session already holds mapped and so outlives every process that writes it (S-9).
    reported_slots: Vec<bool>,
    /// How many entries of each slot's `uncovered_children` ring have been handed out already, so
    /// `poll_uncovered_children` names each child exactly once. Indexed by SLOT like `reported_slots`,
    /// and for the same reason. An entry claimed but not yet written (pid 0) stops the walk for that
    /// slot until the next poll - the writer fills it within a few instructions of claiming it.
    consumed_children: Vec<u32>,
    /// The other processes on the session clock, watched so the session lasts as long as any of them
    /// runs and not only as long as the one it launched (ADR-16).
    family: family::Family,
    /// The full path of the launched process's executable, read before it was let go: once it has ended
    /// the system no longer says (ADR-4, 2026-11-11). `None` when it would not say even then.
    root_image: Option<String>,
    /// What every jump and change of speed is announced on, so the processes of the session set their timers
    /// again (ADR-36).
    changes: ChangeEvents,
    /// The session lock, held for as long as the session lives. Dropped last, so a second core
    /// cannot start until this one has released the control block it was using.
    _lock: SessionLock,
}

/// What `prepare` hands over once the target runs: everything a session cannot work out for itself.
pub(crate) struct SessionStart {
    pub(crate) pid: u32,
    /// The launched process's slot in the registry, or `None` when its hook could not claim one.
    pub(crate) parent_slot: Option<usize>,
    pub(crate) control: ControlView,
    pub(crate) hprocess: HANDLE,
    pub(crate) start_real: i64,
    pub(crate) sleep_bias0: i64,
    pub(crate) tz_bias: i32,
    pub(crate) zone: zone_name::SessionZoneName,
    pub(crate) scale_duration: bool,
    pub(crate) scale_qpc: bool,
    pub(crate) root_image: Option<String>,
    pub(crate) changes: ChangeEvents,
    pub(crate) lock: SessionLock,
}

/// Both clocks at one instant, in raw UTC FILETIME ticks. The core formats them.
pub struct SessionState {
    pub fake_ft: i64,
    pub real_ft: i64,
    pub multiplier: i64,
    pub tz_bias: i32,
    pub elapsed_fake_ms: i64,
    pub elapsed_real_ms: i64,
    /// How long the machine has slept since the session started, in milliseconds (R5-P1, R5-D1). The
    /// session clock stands still while the machine sleeps (ADR-5) - its real base is the unbiased
    /// interrupt time, which leaves sleep out - so this is the time the session did not count, and the
    /// core says so. Measured as the growth of the sleep bias (`chrono_ctl::sleep_bias`), which Windows
    /// moves only when the machine wakes, so it is exact rather than a difference of two clocks.
    pub host_slept_ms: i64,
    /// Whether the duration axes are standing at the end of their range - see
    /// [`SessionState::duration_at_range_end`]. Carried on the snapshot rather than recomputed by the
    /// reader, because it depends on the same `now_real` the rest of this snapshot was taken at.
    duration_saturated: bool,
}

/// The fake wall instant at `now_real`, from the anchor and the rate.
///
/// This is the SAME projection the hook computes inside the target (`chrono_hook::compute_fake`),
/// clamp included, and it has to stay that way: this one is what the session REPORTS about itself,
/// so a difference between them is the tool lying about its own clock. Wrapping here did exactly
/// that at the end of the range - measured at 30828-09-01 under the maximum multiplier, the target
/// held at the clamp while `state` announced the year -27627, a date no channel ever showed anyone,
/// in the event the panel and the evidence export are built from (R2-X2).
pub fn project_fake_ft(anchor_fake: i64, anchor_real: i64, now_real: i64, multiplier: i64) -> i64 {
    chrono_ctl::fake_wall_at(anchor_fake, anchor_real, now_real, multiplier)
}

/// Fake ticks elapsed since the session started: what was banked in earlier rate segments (`before`),
/// plus the current segment, which began at `segment_real0`, at the rate in force. Frozen (m = 0)
/// contributes nothing, which is correct - a frozen clock spends no fake time.
///
/// Saturating, and never below the banked amount (R5-P17). It wrapped until R5: at the maximum multiplier
/// the product passed the top of an i64 about 10.7 days in, and `state`, `ended` and the report announced a
/// NEGATIVE fake elapsed time of some nine hundred million seconds. Standing at the top is still not a true
/// number, which is why it never comes alone: the duration axis runs at a rate at least this one from a base
/// at zero or above, so it reaches the top first and `time.duration_axis_clamped` says so
/// (`chrono_ctl::dur_axis_at_range_end`).
fn fake_elapsed_ticks(before: i64, segment_real0: i64, now_real: i64, m: i64) -> i64 {
    let segment = now_real.saturating_sub(segment_real0).max(0).saturating_mul(m.max(0));
    before.saturating_add(segment)
}

// The session range is stated twice: in `chrono-core`, which admits a moment and depends on nothing,
// and in `chrono-ctl`, whose clamp the hook holds the clock to. This crate sees both, so it checks
// them when it compiles - the gate that lets a moment in and the clamp that keeps it cannot drift
// apart without the build failing (R4-S7, R4-S9).
const _: () = {
    assert!(
        chrono_core::FAKE_WALL_MAX == chrono_ctl::FAKE_WALL_MAX,
        "the last instant a session may start at must be the instant the hook clamps to"
    );
    assert!(
        (chronomock::ZONE_BIAS_MAX_MIN as i64) * 60 * 10_000_000 <= chrono_ctl::MAX_ZONE_BIAS_TICKS,
        "every zone the session accepts must fit the headroom the clamp leaves for the local-time channels"
    );
};

impl SessionState {
    /// Whether the fake wall clock is standing on the last instant this build can represent. The
    /// session is then doing less than it promised - the clock has stopped while fake time is still
    /// being counted - so the core says so rather than let the reader infer it from a still picture
    /// (untouchable rule 6, R2-X2).
    pub fn clock_at_range_end(&self) -> bool {
        self.fake_ft >= chrono_ctl::FAKE_WALL_MAX
    }

    /// Whether the monotonic DURATION axes have reached the end of their range and are standing.
    ///
    /// The wall clock has had `clock_at_range_end` since R2-X2. The three duration axes - the ones
    /// untouchable rule 3 is actually about - had nothing: they wrapped, which sent a clock the rule
    /// says never rewinds backwards by centuries in a single step, invisibly. They saturate now, and
    /// this is what makes the standing detectable, so the session can say it rather than let a reader
    /// discover a frozen elapsed counter on their own (rule 6).
    pub fn duration_at_range_end(&self) -> bool {
        self.duration_saturated
    }
}

/// The pids a parent's ring holds past what was already taken, and how far the taking got (R4-N18).
/// `read(at)` is entry `at`, 0 for one claimed and not written yet. A parent that may still run writes it
/// soon, so the walk stops there and the next poll reads on. One that has ended never will, and its
/// hole used to hold back every entry after it for the rest of the session - those children were then
/// only counted, never named. It is stepped over now, and the child it stood for stays in the count.
fn ring_pids(taken: usize, named: usize, writer_may_run: bool, read: impl Fn(usize) -> u32) -> (Vec<u32>, usize) {
    let mut pids = Vec::new();
    let mut at = taken;
    while at < named {
        let pid = read(at);
        if pid == 0 && writer_may_run {
            break;
        }
        if pid != 0 {
            pids.push(pid);
        }
        at += 1;
    }
    (pids, at)
}

/// An uncovered child, named only when the process under its pid is one the family started (R4-N13).
/// The hook wrote the pid at the spawn, and the name is asked up to a poll later, so a child that ended
/// in between left its pid to anybody. The snapshot's parent decides, as it does for a family member
/// (`family::member_of_family`): a process started from outside the family is a stranger, and the child
/// is reported the way an ended one is, by its pid alone. A snapshot that could not be read names it as
/// before. Between the snapshot and the open behind `describe` the pid would have to be freed and taken
/// again, which is the window of a few instructions.
fn name_if_ours(
    pid: u32,
    parent_pid: u32,
    known: &HashSet<u32>,
    entries: Option<&[tree::ProcessEntry]>,
    describe: impl FnOnce(u32) -> (Option<String>, Option<String>),
) -> UncoveredChild {
    let (image, command_line) = match family::member_of_family(pid, known, entries) {
        Some(_) => describe(pid),
        None => (None, None),
    };
    UncoveredChild { pid, parent_pid, image, command_line }
}

/// The family is alive when the launched process is, or any other process on its clock - asked in that
/// order (R4-N11). A child the hook follows signs in to the registry while its parent is still inside
/// the call that creates it, so a launched process that has ended left every child it started in the
/// registry already. Asked the other way round, a launched process that started a child and ended
/// between the two looks was seen ended next to a registry read from before the child, and the session
/// closed under a running application. Both looks always happen: the registry read also keeps the
/// family's own list current.
fn alive_in_order<S>(session: &mut S, launched: fn(&S) -> bool, others: fn(&mut S) -> bool) -> bool {
    let launched = launched(session);
    others(session) || launched
}

impl Session {
    /// The live session of a target that has just been let go. The launched process's slot is marked
    /// reported, since its coverage is handed back beside the session - without that the first child poll
    /// would emit it a second time.
    pub(crate) fn begin(start: SessionStart) -> Session {
        let mut reported_slots = vec![false; MAX_COV_PIDS];
        if let Some(slot) = start.parent_slot {
            reported_slots[slot] = true;
        }
        let (ctl_addr, hmap) = start.control.into_session();
        Session {
            pid: start.pid,
            ctl_addr,
            hmap,
            hprocess: start.hprocess,
            start_real: start.start_real,
            fake_elapsed_before: std::cell::Cell::new(0),
            rate_segment_real0: std::cell::Cell::new(start.start_real),
            sleep_bias0: start.sleep_bias0,
            tz_bias: start.tz_bias,
            zone: start.zone,
            scale_duration: start.scale_duration,
            scale_qpc: start.scale_qpc,
            reported_slots,
            consumed_children: vec![0; MAX_COV_PIDS],
            family: family::Family::new(MAX_COV_PIDS, start.parent_slot),
            root_image: start.root_image,
            changes: start.changes,
            _lock: start.lock,
        }
    }

    fn ctl(&self) -> *const Ctl {
        self.ctl_addr as *const Ctl
    }

    /// Read both clocks now. Fake = the anchor projected by the real elapsed time,
    /// real = the actual system time (the core is not hooked, so this is genuine).
    pub fn state(&self) -> SessionState {
        let (a_fake, a_real, m) = unsafe { read_anchor(self.ctl()) };
        let now_real = quitp_now();
        let fake_ft = project_fake_ft(a_fake, a_real, now_real, m);
        // Read from the SAME anchor snapshot and the same `now_real` as the projection above, so the
        // flag describes the numbers beside it rather than a moment slightly later.
        let dur = unsafe { read_dur(self.ctl()) };
        SessionState {
            fake_ft,
            real_ft: real_system_filetime(),
            multiplier: m,
            tz_bias: self.tz_bias,
            elapsed_fake_ms: self.fake_elapsed_ticks(now_real, m) / 10_000,
            elapsed_real_ms: now_real.saturating_sub(self.start_real).max(0) / 10_000,
            host_slept_ms: sleep_bias_now().saturating_sub(self.sleep_bias0).max(0) / 10_000,
            duration_saturated: chrono_ctl::dur_axis_at_range_end(dur.quit_c0, dur.q0, dur.m, now_real),
        }
    }

    /// Fake ticks elapsed since the session started - see [`fake_elapsed_ticks`].
    fn fake_elapsed_ticks(&self, now_real: i64, m: i64) -> i64 {
        fake_elapsed_ticks(self.fake_elapsed_before.get(), self.rate_segment_real0.get(), now_real, m)
    }

    /// End the current rate segment at `now_real`, banking its fake time.
    fn close_rate_segment(&self, now_real: i64, m: i64) {
        self.fake_elapsed_before.set(self.fake_elapsed_ticks(now_real, m));
        self.rate_segment_real0.set(now_real);
    }

    /// Whether the target process is still running.
    pub fn is_alive(&self) -> bool {
        unsafe { WaitForSingleObject(self.hprocess, 0) == WAIT_TIMEOUT }
    }

    /// Start watching the processes that joined the session since the last call, and stop watching
    /// the ones that ended. Cheap enough for the child poll: a new member costs one open and one
    /// process snapshot, a known one a zero-length wait.
    pub fn refresh_family(&mut self) {
        // The creation time rides along with the pid (R4-N12), read after `read_pid` saw the pid.
        let published: Vec<family::SignedIn> = (0..MAX_COV_PIDS)
            .map(|slot| (slot, unsafe { read_pid(self.ctl(), slot) }))
            .filter(|&(_, pid)| pid != 0)
            .map(|(slot, pid)| family::SignedIn {
                slot,
                pid,
                created: unsafe { read_created(cov_at(self.ctl(), slot)) },
                windowed: unsafe { read_subsystem(cov_at(self.ctl(), slot)) } != SUBSYSTEM_CONSOLE,
            })
            .collect();
        self.family.refresh(self.pid, &published);
    }

    /// Whether any process on the session clock is still running: the launched one, or any the hook
    /// followed into. A launcher that started the application and ended leaves the session running
    /// for the application (ADR-16).
    pub fn family_alive(&mut self) -> bool {
        alive_in_order(self, Self::is_alive, Self::others_alive)
    }

    /// Whether a process besides the launched one is on the session clock, from the registry as it
    /// stands now.
    fn others_alive(&mut self) -> bool {
        self.refresh_family();
        !self.family.living().is_empty()
    }

    /// Whether every process that signed in to this session is a console program, by the subsystem each
    /// hook recorded in its slot (ADR-4, owner decision 2026-10-27). A family that ended inside the guard
    /// window is a suspected hand-off only when it held a windowed program, because a hand-off is what the
    /// second instance of a windowed application does. A family of console tools that ended there simply
    /// did its work quickly. See `only_console` for every doubt that keeps the suspicion.
    pub fn family_only_console(&self) -> bool {
        let claims = unsafe { read_pid_count(self.ctl()) };
        let slots: Vec<Option<u32>> = (0..(claims as usize).min(MAX_COV_PIDS))
            .map(|slot| {
                let published = unsafe { read_pid(self.ctl(), slot) } != 0;
                published.then(|| unsafe { read_subsystem(cov_at(self.ctl(), slot)) })
            })
            .collect();
        only_console(claims, &slots)
    }

    /// The processes besides the launched one that were running when the family was last refreshed.
    pub fn living_family(&self) -> Vec<FamilyMember> {
        self.family.living()
    }

    /// The executables of the family's windowed processes, the launched one first. The launched process
    /// counts as windowed unless its hook recorded the console subsystem - a process that never signed
    /// in recorded nothing, and the doubt keeps it, as `only_console` does.
    fn windowed_images(&self) -> Vec<String> {
        let root_windowed = match self.family.root_slot() {
            Some(slot) => (unsafe { read_subsystem(cov_at(self.ctl(), slot)) }) != SUBSYSTEM_CONSOLE,
            None => true,
        };
        let root = self.root_image.clone().filter(|_| root_windowed);
        root.into_iter().chain(self.family.windowed_images().iter().cloned()).collect()
    }

    /// The pids this session holds as its own: the launched process, whose handle it keeps for its whole
    /// life, and the members it watches, each through a handle of its own. A held handle keeps the system
    /// from handing the pid on, so each of these still names the process it was taken for - which a pid
    /// noted once and kept does not (ADR-4, 2026-11-11). The watch is as fresh as the last `family_alive`.
    fn held_pids(&self) -> HashSet<u32> {
        std::iter::once(self.pid).chain(self.family.living().into_iter().map(|m| m.pid)).collect()
    }

    /// Whether a process of this session shows a visible window now (ADR-4, 2026-11-11): one the session
    /// holds, or a child the hook never entered (`unhooked`) that still runs the executable it was named
    /// with. A pid the session neither holds nor can confirm may belong to another program by now, and that
    /// program's window is not one the tester saw of this application.
    pub fn family_shows_window(&self, unhooked: &[UncoveredChild]) -> bool {
        let owners = handoff::visible_window_owners();
        !owners.is_empty() && handoff::owned_by_member(&owners, &self.held_pids(), unhooked, handoff::full_path_of)
    }

    /// The processes outside this session that run the executable of a windowed process of it: the copies
    /// a single-instance application may have handed its work to (ADR-4, 2026-11-11). The session's own
    /// processes are told apart the way `family_shows_window` tells them - held, or a child the hook never
    /// entered (`unhooked`) that still runs the file it was named with - so a copy that came to hold the
    /// pid of a child gone long ago is still a copy. An error is the process list's own.
    pub fn running_copies(&self, unhooked: &[UncoveredChild]) -> Result<Vec<RunningCopy>, String> {
        let mut members = self.held_pids();
        members.extend(
            unhooked.iter().filter(|child| handoff::still_the_child(child, &handoff::full_path_of)).map(|child| child.pid),
        );
        handoff::running_copies(&self.windowed_images(), &members)
    }

    /// A watch for programs of the application that Windows starts for it, with no hook in them
    /// ([`OutsideStarts`]).
    pub fn outside_starts(&self, folders: ApplicationFolders) -> OutsideStarts {
        // SAFETY: the session holds the target's handle for its whole life.
        OutsideStarts::new(folders, unsafe { process_created(self.hprocess) })
    }

    /// Look for such programs once. The processes under which one is looked for are as fresh as the last
    /// `family_alive`. An error is the process list's own.
    pub fn look_outside(&self, watch: &mut OutsideStarts) -> Result<(), String> {
        watch.look(&self.held_pids())
    }

    /// Whether the hook in the process `pid`, created at `created` where that is known, signed in to this
    /// session. Read it BEFORE `end`, while the block is still mapped.
    pub fn signed_in(&self, pid: u32, created: Option<u64>) -> bool {
        // SAFETY: the block is this session's own, mapped until it ends.
        unsafe { find_pid_slot(self.ctl(), pid, created) }.is_some()
    }

    /// The target's exit code, once it has exited. Whether it has is the signalled process object's to
    /// say, not the code's (R4-N19): 259 is also a code a program can end with, and read as "still
    /// running" it took the launched application's real exit code off the report.
    pub fn exit_code(&self) -> Option<i32> {
        if self.is_alive() {
            return None;
        }
        let mut code: u32 = 0;
        unsafe { GetExitCodeProcess(self.hprocess, &mut code).is_ok().then_some(code as i32) }
    }

    fn ctl_mut(&self) -> *mut Ctl {
        self.ctl_addr as *mut Ctl
    }

    /// Change the multiplier in flight, re-anchoring from the current clock so the
    /// fake time is continuous across the change (ADR-5): the fake instant now becomes
    /// the new fake anchor and the real clock now the new real anchor.
    ///
    /// The duration axes are re-anchored the SAME way, in the same seqlock transaction. Without it, a
    /// smaller multiplier would retroactively rescale the whole `(real_now - dur_q0)` history and rewind
    /// GetTickCount64/QUIT (H-1) - a violation of untouchable rule 3. `chrono_ctl::rebase` freezes each
    /// axis where it stands under the OLD multiplier and re-bases it at `now`, so it continues from there
    /// at the new speed without ever going backward. It reads `now` and the QPC inside its own write
    /// (R4-S3, F3): read here, before the write opened, they left a reader of the old anchor room to take
    /// a later clock and answer above where the axis then carried on. The wall anchor goes through the
    /// same clamped projection the hook serves and `state` reports (R4-S7a).
    pub fn set_multiplier(&self, m: i64) {
        let ctl = self.ctl_mut();
        // SAFETY: the block of this session, mapped until it ends, and one write.
        let done = unsafe { self.changes.announce(ctl, || rebase(ctl, m, quitp_now, qpc_now)) };
        // Bank the fake time spent at the OLD rate before the new one starts, so elapsed stays an
        // integral over the whole session instead of being rescaled by whatever the latest rate is.
        self.close_rate_segment(done.now, done.old_m);
    }

    /// Jump the wall clock to `to_ft` (UTC FILETIME), keeping the current multiplier.
    /// The duration axis anchors separately in the hook, so it is not affected - a
    /// backward jump never rewinds it (untouchable rule 3).
    pub fn jump(&self, to_ft: i64) {
        let now = quitp_now();
        let (_, _, cur_m) = unsafe { read_anchor(self.ctl()) };
        self.land(to_ft, now, cur_m);
    }

    /// Put the wall clock on `to_ft` at the real instant `now`, and tell the processes of the session.
    fn land(&self, to_ft: i64, now: i64, m: i64) {
        let ctl = self.ctl_mut();
        // SAFETY: the block of this session, mapped until it ends, and one write.
        unsafe { self.changes.announce(ctl, || write_anchor(ctl, to_ft, now, m)) };
        self.zone.note_landing(to_ft);
    }

    /// The session zone bias in minutes (UTC = local + bias) - the zone a jump that names none is
    /// read in, like every other moment of this session (untouchable rule 2).
    pub fn tz_bias(&self) -> i32 {
        self.tz_bias
    }

    /// Whether the runtimes built on ICU find no zone for this session (ADR-26): its offset is neither a
    /// whole hour from -12:00 to +14:00, which ICU names from the bias, nor one a real Windows zone has kept
    /// since before the session's start, whose key name the zone would borrow. Such a runtime then shows
    /// the zone without a name, or shows UTC (measured 2026-11-12).
    pub fn zone_unnamed_for_icu(&self) -> bool {
        self.zone.unnamed_for_icu()
    }

    /// Whether a jump took the clock to before the period of the key name the zone borrowed (ADR-26). ICU
    /// reads the zone of that name with its whole history, so a program built on it can show the offset
    /// that zone had at the date jumped to: measured 2026-11-12 at +05:30 jumped to 1944, Node.js and Deno
    /// showed India's war time, +06:30, and Bun kept +05:30.
    pub fn jumped_before_zone_name(&self) -> bool {
        self.zone.left_period()
    }

    /// Jump the wall clock by ONE shift step from its CURRENT fake value, keeping the
    /// multiplier. Fixed-length units add a tick delta (sub-second precision preserved) -
    /// calendar units (months/quarters/years) fold through the civil date in the session
    /// zone. Computed under ONE anchor read so no real time leaks between reading the
    /// current fake and re-anchoring - a calendar jump is as race-free as a fixed one
    /// (ADR-5). Returns Err if the step is unsupported (business days) or overflows.
    pub fn jump_step(
        &self,
        step: &chronomock::calc::Step,
    ) -> Result<(), chronomock::calc::EvalError> {
        let now = quitp_now();
        let (a_fake, a_real, cur_m) = unsafe { read_anchor(self.ctl()) };
        // From the clock the target actually reads, clamp included - see `set_multiplier` (R4-S7a).
        let fake_now = project_fake_ft(a_fake, a_real, now, cur_m);
        let target = chrono_core::step_target(fake_now, self.tz_bias, step)?;
        self.land(target, now, cur_m);
        Ok(())
    }

    /// How many timers of the whole family a jump or a change of speed did not reach so far (ADR-36), which
    /// the audit says (`timer.left_behind`). Every slot is read, published or not - a slot reserved by a
    /// process whose hook has not finished yet counts zero, and one whose process has ended still holds what
    /// it counted (S-9). Read it before the session puts the speed back to x1 at its end, which is a change
    /// of speed like any other.
    pub fn timers_left_behind_total(&self) -> u64 {
        (0..MAX_COV_PIDS).fold(0u64, |sum, slot| {
            // SAFETY: the block is this session's own, mapped until it ends, and the index is inside its table.
            sum.saturating_add(unsafe { read_timers_left_behind(cov_at(self.ctl(), slot)) })
        })
    }

    /// Scan the PID registry for processes not yet reported (children that joined the
    /// session after `prepare`, ADR-3) and return each one's OWN coverage. Idempotent:
    /// a slot is returned exactly once across calls.
    ///
    /// A child's evidence cannot be lost here any more, however briefly it lived: its coverage sits
    /// in the control block this session holds mapped from `prepare` to `end`, so the poll reads
    /// what the child wrote whether or not the child is still alive. That is the whole of S-9 - the
    /// coverage used to live in a section the child's own handle kept alive, and a helper shorter
    /// than the poll interval took its evidence with it every single time.
    pub fn poll_new_coverage(&mut self) -> Vec<(u32, Coverage)> {
        let mut out = Vec::new();
        unsafe {
            for i in 0..MAX_COV_PIDS {
                let pid = read_pid(self.ctl(), i);
                // 0 = empty or reserved-but-not-yet-published - skip and retry later.
                if pid == 0 || self.reported_slots[i] {
                    continue;
                }
                let cov = cov_at(self.ctl(), i);
                let coverage =
                    gather_coverage(cov, read_installed(cov), self.scale_duration, self.scale_qpc);
                self.reported_slots[i] = true;
                out.push((pid, coverage));
            }
        }
        out
    }

    /// Children that hooked processes spawned and the hook did not follow into, not seen before -
    /// each named once, with the image name resolved NOW, while the child is most likely still alive.
    ///
    /// The pid comes from the parent's slot (the hook wrote it at the spawn, see
    /// `chrono_ctl::record_uncovered_child`), and only the pid: a detour must not allocate, so naming
    /// happens here, on the mechanism side, from a snapshot the OS still holds. A child that has
    /// already exited keeps its pid and loses its name - the report says so rather than guessing - and
    /// so does one whose pid a process from outside the family has taken since (R4-N13).
    ///
    /// Called at the child poll cadence (about every 100 ms) so a short-lived child is usually still
    /// there to be named, and once more at the end so a late spawn is not lost. A parent whose ring
    /// overflowed still reports every pid it managed to record, and `uncovered_children_total` (the
    /// sum of the counters) carries the ones it could not.
    pub fn poll_uncovered_children(&mut self) -> Vec<UncoveredChild> {
        // The family as it stands now, so a parent that has ended is known to have ended (R4-N18).
        self.refresh_family();
        let mut found: Vec<(u32, u32)> = Vec::new();
        for slot in 0..MAX_COV_PIDS {
            // SAFETY: the control block stays mapped for the whole session, and each read is of one
            // published field.
            let parent = unsafe { read_pid(self.ctl(), slot) };
            if parent == 0 {
                continue;
            }
            let cov = unsafe { cov_at(self.ctl(), slot) };
            let count = unsafe { read_uncovered_children_count(cov) } as usize;
            let named = count.min(chrono_ctl::UNCOVERED_CHILDREN_MAX);
            let writer_may_run = self.slot_may_run(slot);
            let (pids, taken) = ring_pids(self.consumed_children[slot] as usize, named, writer_may_run, |at| {
                // SAFETY: as above, `at` is below the ring's length.
                unsafe { read_uncovered_child(cov, at) }
            });
            self.consumed_children[slot] = taken as u32;
            found.extend(pids.into_iter().map(|pid| (parent, pid)));
        }
        if found.is_empty() {
            return Vec::new();
        }
        let known: HashSet<u32> = std::iter::once(self.pid)
            .chain((0..MAX_COV_PIDS).map(|slot| unsafe { read_pid(self.ctl(), slot) }))
            .filter(|&pid| pid != 0)
            .collect();
        let entries = tree::process_entries().ok();
        found
            .into_iter()
            .map(|(parent, pid)| name_if_ours(pid, parent, &known, entries.as_deref(), describe_process))
            .collect()
    }

    /// Whether the process in sign-in slot `slot` may still write to its ring: running when the family
    /// was last refreshed, or not looked at yet. The launched process is asked through the session's own
    /// handle.
    fn slot_may_run(&self, slot: usize) -> bool {
        if self.family.is_root(slot) {
            return self.is_alive();
        }
        self.family.may_run(slot)
    }

    /// Every uncovered child every hooked process reported, ring overflow included - the number the
    /// audit owes when the named list is shorter than the truth.
    pub fn uncovered_children_total(&self) -> u32 {
        let mut total: u32 = 0;
        unsafe {
            for i in 0..MAX_COV_PIDS {
                if read_pid(self.ctl(), i) == 0 {
                    continue;
                }
                total = total.saturating_add(read_uncovered_children_count(cov_at(self.ctl(), i)));
            }
        }
        total
    }

    /// Every published process's coverage as it stands NOW, reported or not.
    ///
    /// `poll_new_coverage` answers "who joined since last time" and hands each process out exactly
    /// once, which is right for discovery and wrong for counts: the parent's one event is emitted
    /// about 300 ms after resume, inside the ADR-4 guard window, so its call counts are the first
    /// blink of the session and never move again. Measured - a probe that read the clock 25 times
    /// over five seconds was reported as "2 calls", and that number is what the report, the panel and
    /// the exported evidence all showed under "how many times" (R2-X8). The caller emits this at the
    /// end so the counts describe the session that ran.
    pub fn read_all_coverage(&self) -> Vec<(u32, Coverage)> {
        let mut out = Vec::new();
        unsafe {
            for i in 0..MAX_COV_PIDS {
                let pid = read_pid(self.ctl(), i);
                if pid == 0 {
                    continue; // empty, or reserved but not yet published
                }
                let cov = cov_at(self.ctl(), i);
                out.push((
                    pid,
                    gather_coverage(cov, read_installed(cov), self.scale_duration, self.scale_qpc),
                ));
            }
        }
        out
    }

    /// Whether a process of this session started a WebView2 browser with the session's switches written on
    /// its command line (ADR-33).
    pub fn gave_engine_switches(&self) -> bool {
        // SAFETY: the block is this session's own, mapped until it ends, and the index is inside its table.
        (0..MAX_COV_PIDS).any(|i| unsafe { read_engine_given_switches(cov_at(self.ctl(), i)) })
    }

    /// How many processes of this session ran with NO coverage slot, because the registry was already
    /// full. Zero for every ordinary session - `MAX_COV_PIDS` is 4096 and slots are never reused, so a
    /// long session whose application keeps starting short helpers is the realistic way past it (R5-P26).
    ///
    /// These processes are invisible to `poll_new_coverage` - they published no pid, because they had
    /// nowhere to publish one - so the family count and the coverage list are both short by this many,
    /// and nothing else in the audit can say so. Read it BEFORE `end`, while the block is still mapped.
    pub fn uncovered_process_count(&self) -> u32 {
        uncovered_from_attempts(unsafe { read_pid_count(self.ctl()) })
    }

    /// How many processes that signed in to this session would not let the core wait on them (R5-D3).
    /// The session lasts while a process on its clock runs (ADR-16), and these it cannot see close, so it
    /// may have ended while one of them still ran - which from then on ran on the real clock.
    pub fn unwatchable_member_count(&self) -> u32 {
        self.family.unwatchable()
    }

    /// Stop the application, for the one case where letting it run would be worse than not running it:
    /// the opening verdict says the substitution did not take effect, so every minute the tester spends
    /// in it produces evidence about the REAL clock while looking like a time-shifted run. Coverage
    /// already gathered stays valid and is still reported - this ends processes, not the audit.
    ///
    /// The whole family, not the launched process alone (R4-S5): whatever it had started in its first
    /// moments used to run on. The registry and the ring are read here, while the block is mapped, and
    /// `ending` confirms every process by its creation time before ending it. What is still running
    /// afterwards is named in the answer, and a family that could be looked for only in part says why.
    pub fn terminate_family(&self) -> FamilyEnd {
        let ctl = self.ctl();
        let slots: Vec<ending::Known> = (0..MAX_COV_PIDS)
            .map(|slot| (slot, unsafe { read_pid(ctl, slot) }))
            .filter(|&(_, pid)| pid != 0)
            .map(|(slot, pid)| ending::Known { pid, born: unsafe { read_created(cov_at(ctl, slot)) } })
            .collect();
        let ring: Vec<u32> = (0..MAX_COV_PIDS)
            .filter(|&slot| unsafe { read_pid(ctl, slot) } != 0)
            .flat_map(|slot| {
                let cov = unsafe { cov_at(ctl, slot) };
                let named = unsafe { read_uncovered_children_count(cov) } as usize;
                (0..named.min(chrono_ctl::UNCOVERED_CHILDREN_MAX)).map(move |i| unsafe { read_uncovered_child(cov, i) })
            })
            .filter(|&pid| pid != 0)
            .collect();
        ending::end_family(self.hprocess, self.pid, &slots, &ring)
    }

    /// Release our own handles. The target keeps its own mapped view of the control
    /// block, so its hooks keep working after we detach (full residue cleanup is a
    /// later slice).
    ///
    /// Kept as the explicit way to end a session (it reads as one at every call site), but the release
    /// itself lives in `Drop`: every path out of the core called this today, and the first `?` or early
    /// `return` added next to one would have leaked the process handle, the control mapping and every
    /// coverage section - silently, since nothing observes a leaked handle until the machine is short of
    /// them.
    pub fn end(self) {
        drop(self);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        unsafe {
            // Every ordered way out of a session passes here, so this is where the block learns the
            // session is over (R4-W2): a process of it that starts a child later does not hand that
            // child a clock nobody drives, and the next core can say what it took over. A core that is
            // killed never gets here, which the session's identity in the block covers instead.
            mark_ended(self.ctl_addr as *mut Ctl);
            let _ = UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
                Value: self.ctl_addr as *mut c_void,
            });
            let _ = CloseHandle(self.hmap);
            let _ = CloseHandle(self.hprocess);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A launcher that signs a child in and ends between the two looks: running and alone at the first
    /// look, ended with the child in the registry from the second on. Each look counts itself.
    struct LauncherWorld {
        looks: std::cell::Cell<u32>,
    }

    fn launcher_runs(world: &LauncherWorld) -> bool {
        let look = world.looks.get();
        world.looks.set(look + 1);
        look == 0
    }

    fn child_signed_in(world: &mut LauncherWorld) -> bool {
        let look = world.looks.get();
        world.looks.set(look + 1);
        look >= 1
    }

    /// A ring entry claimed and never written stops the walk while its writer may still run, and is
    /// stepped over once it cannot (R4-N18): the children after it used to wait for it for good.
    #[test]
    fn a_hole_left_by_a_parent_that_ended_does_not_hold_back_the_children_after_it() {
        let ring = [5, 0, 7];
        let read = |at: usize| ring[at];
        assert_eq!(super::ring_pids(0, 3, true, read), (vec![5], 1), "a running writer is waited for");
        assert_eq!(super::ring_pids(1, 3, true, read), (vec![], 1), "and waited for on the next poll too");
        assert_eq!(super::ring_pids(0, 3, false, read), (vec![5, 7], 3), "an ended writer's hole is stepped over");
        assert_eq!(super::ring_pids(3, 3, false, read), (vec![], 3), "nothing past what the ring names");
        assert_eq!(super::ring_pids(0, 2, true, |at| [9, 8][at]), (vec![9, 8], 2));
    }

    fn entry(pid: u32, parent: u32, image: &str) -> super::tree::ProcessEntry {
        super::tree::ProcessEntry { pid, parent, image: image.to_string() }
    }

    fn described(pid: u32) -> (Option<String>, Option<String>) {
        (Some(format!("p{pid}.exe")), Some(format!("p{pid}.exe --flag")))
    }

    /// An uncovered child is named only while the snapshot shows the family started it (R4-N13). A
    /// stranger under its pid is never asked, so its name and command line cannot stand in for the
    /// child's.
    #[test]
    fn a_stranger_under_an_uncovered_child_s_pid_does_not_lend_it_a_name() {
        let known: HashSet<u32> = [10, 11].into_iter().collect();
        let list = [entry(20, 11, "child.exe"), entry(21, 4, "stranger.exe")];
        let named = super::name_if_ours(20, 11, &known, Some(&list), described);
        assert_eq!(named.image.as_deref(), Some("p20.exe"));
        assert_eq!(named.command_line.as_deref(), Some("p20.exe --flag"));
        let stranger = super::name_if_ours(21, 11, &known, Some(&list), |_| panic!("a stranger was asked"));
        assert_eq!((stranger.pid, stranger.parent_pid, stranger.image, stranger.command_line), (21, 11, None, None));
        let ended = super::name_if_ours(22, 11, &known, Some(&list), |_| panic!("an ended child was asked"));
        assert_eq!((ended.image, ended.command_line), (None, None));
        let unread = super::name_if_ours(23, 11, &known, None, described);
        assert_eq!(unread.image.as_deref(), Some("p23.exe"), "an unreadable snapshot names as before");
    }

    /// The family is asked about in the order that cannot miss a child (R4-N11), and the registry is read
    /// every time. The same world asked registry first reads as a family that has ended.
    #[test]
    fn a_child_signed_in_just_before_its_launcher_ended_keeps_the_family_alive() {
        let mut world = LauncherWorld { looks: std::cell::Cell::new(0) };
        assert!(super::alive_in_order(&mut world, launcher_runs, child_signed_in));
        assert_eq!(world.looks.get(), 2, "the registry was not read while the launcher ran");

        let mut world = LauncherWorld { looks: std::cell::Cell::new(0) };
        let others = child_signed_in(&mut world);
        let registry_first = others || launcher_runs(&world);
        assert!(!registry_first, "this world does not reproduce the race the order is there for");
    }

    /// R2-X2. The projection the core reports has to be the one the target sees - the hook clamps at
    /// the end of the range, so this must clamp there too. Before it did, a session at the edge showed
    /// the tester a date fifty thousand years away from the one the app was reading.
    #[test]
    fn the_reported_clock_clamps_where_the_hook_clamps_and_never_wraps() {
        let max = chrono_ctl::FAKE_WALL_MAX;

        // Ordinary session: the anchor plus the elapsed real time times the rate, untouched.
        assert_eq!(project_fake_ft(1_000, 100, 160, 60), 1_000 + 60 * 60);
        // Frozen: the rate is zero, so the clock stands at the anchor.
        assert_eq!(project_fake_ft(1_000, 100, 10_000_000, 0), 1_000);

        // A rate big enough to run past the end of the range holds AT the edge - never a wrapped
        // number, and above all never a NEGATIVE one, which is what a wrapping multiply produced.
        let far = project_fake_ft(max - 10_000_000, 0, 1_000_000, chrono_core::MULTIPLIER_MAX);
        assert_eq!(far, max);
        assert!(far > 0, "a clock that wrapped past i64::MAX reads as a date before year one");

        // Starting ON the edge stays on it rather than stepping off the end.
        assert_eq!(project_fake_ft(max, 0, 10_000_000, 1), max);

        // And the clamp leaves room for the largest zone bias, so the local-time channels can express
        // the same instant without overflowing (R2-X7 - that overflow sent GetLocalTime back to the
        // REAL clock while the UTC channels stayed fake).
        assert!(i64::MAX - max >= chrono_ctl::MAX_ZONE_BIAS_TICKS);
    }

    /// R5-P17. The fake elapsed time stands at the top of its range instead of wrapping to a negative
    /// number, and a reading behind the segment's start adds nothing.
    #[test]
    fn the_fake_elapsed_time_saturates_and_never_goes_negative() {
        let m = chrono_core::MULTIPLIER_MAX;
        // Eleven days of real time at the maximum multiplier: the product passes the top of an i64.
        let eleven_days = 10_000_000i64 * 86_400 * 11;
        assert_eq!(fake_elapsed_ticks(0, 0, eleven_days, m), i64::MAX);
        // Banked time plus a segment that would carry it over the top.
        assert_eq!(fake_elapsed_ticks(i64::MAX - 5, 0, 10_000_000, 60), i64::MAX);
        // An ordinary segment.
        assert_eq!(fake_elapsed_ticks(1_000, 10_000_000, 20_000_000, 60), 1_000 + 10_000_000 * 60);
        // Frozen spends nothing, and a clock behind the segment's start adds nothing.
        assert_eq!(fake_elapsed_ticks(1_000, 0, 10_000_000, 0), 1_000);
        assert_eq!(fake_elapsed_ticks(1_000, 10_000_000, 9_000_000, 60), 1_000);
    }
}
