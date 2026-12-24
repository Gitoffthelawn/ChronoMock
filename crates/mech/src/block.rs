//! The session's control block: made, or taken over from a session that is gone, and given the clock and the
//! zone the hook reads.

use std::ffi::c_void;

use chrono_core::{SessionSpec, TimeMode};
use chrono_ctl::frame_stats::FrameStatsSite;
use chrono_ctl::{
    ctl_size, read_ended, write_anchor_full, write_core_created, write_core_pid, write_engine_ask, write_frame_stats, write_header,
    write_scale_dur, write_scale_qpc, write_scale_waits, write_tz_bias, write_zone_name, Ctl, FullAnchor, CTL_LAYOUT_VERSION, CTL_MAGIC,
};
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, INVALID_HANDLE_VALUE};
use windows::Win32::System::Memory::{
    CreateFileMappingW, MapViewOfFile, VirtualQuery, FILE_MAP_ALL_ACCESS, MEMORY_BASIC_INFORMATION, PAGE_READWRITE,
};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::{GetCurrentProcess, GetCurrentProcessId};

use crate::clocks::{qpc_now, quitp_now, sleep_bias_now};
use crate::failure::{win32_detail, PrepareError};
use crate::held::ControlView;
use crate::identity::process_created;
use crate::engine::EngineAsk;
use crate::zone_name::SessionZoneName;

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

/// The control block under the session's name, stamped as this build's and otherwise zero, and what was
/// there before. A block of another version, or one this tool never wrote, is refused.
///
/// # Safety
/// The caller holds the session lock. Everything written here is written under it, so no second core can
/// see a half-made session and take it for an orphan.
pub(crate) unsafe fn take_block() -> Result<(ControlView, Reclaimed), PrepareError> { unsafe {
    // CreateFileMapping zero-initializes the section.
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
    let control = ControlView::new(hmap, view);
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
    Ok((control, reclaimed))
}}

/// This machine's own clocks at the moment a session starts.
#[derive(Clone, Copy)]
pub(crate) struct StartClocks {
    /// The unbiased interrupt time, which the session's real elapsed time is measured from.
    pub(crate) real: i64,
    /// The sleep bias, which says later how long the machine slept.
    pub(crate) sleep_bias: i64,
}

/// Write the session into its block: the anchors of its axes, its speed, its zone, its opt-ins, and last the
/// pair that names its core, which is what lets a hook join.
///
/// # Safety
/// `ctl` must be the live block [`take_block`] returned, with the session lock still held.
pub(crate) unsafe fn write_session(
    ctl: *mut Ctl,
    spec: &SessionSpec,
    a_fake: i64,
    tz_bias: i32,
    zone: &SessionZoneName,
    engine: EngineAsk,
    frame_stats: FrameStatsSite,
) -> StartClocks { unsafe {
    let multiplier = match spec.mode {
        TimeMode::Flow => 1,
        TimeMode::Frozen => 0, // M = 0 holds the wall clock at a_fake
        TimeMode::Multiplier(m) => m,
    };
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
    write_scale_waits(ctl, spec.scale_waits);
    write_engine_ask(ctl, engine);
    write_frame_stats(ctl, frame_stats);
    // The pair that names this session (R4-W2), the pid LAST. Reading our own creation time cannot
    // realistically fail, and if it did the 0 would make every hook refuse to join rather than join
    // a session it cannot tell from another - the target's injection then fails, loudly.
    write_core_created(ctl, process_created(GetCurrentProcess()).unwrap_or(0));
    write_core_pid(ctl, GetCurrentProcessId());
    StartClocks { real: start_real, sleep_bias: sleep_bias0 }
}}

#[cfg(test)]
mod tests {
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
