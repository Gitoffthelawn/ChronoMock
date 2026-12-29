//! The words for the keys the core sends: what a verdict, a reason, an error, a warning or a leftover means
//! to the person reading the terminal, and what to do about it.
//!
//! Every key the core can send has an arm here (`tests/wire_keys.rs` holds the two together). An unknown
//! key - a newer core's - is printed verbatim with its origin rather than smoothed into prose.

/// One-line English headline for a verdict wire token. Upper-case so success and failure are
/// scannable at a glance.
pub(crate) fn verdict_headline(verdict: &str) -> &'static str {
    match verdict {
        "works" => "WORKS - time substitution took effect",
        "partial" => "PARTIAL - time substitution took effect only in part",
        "fails" => "DID NOT TAKE EFFECT - nothing this app read came from the session clock",
        "undetermined" => "UNDETERMINED - coverage could not be established",
        _ => "UNKNOWN",
    }
}

/// English gloss for a reason key. An unknown key yields "" and the caller falls back to the
/// raw key - we never invent an explanation the core did not send.
pub(crate) fn describe_reason(key: &str) -> &'static str {
    match key {
        "session.family_covered" | "coverage.time_channels_covered" => {
            "every process that read time saw the session clock"
        }
        "session.family_partial" | "coverage.time_channels_partial" => {
            "some time channels were covered, some were queried but not covered"
        }
        "session.family_uncovered" | "coverage.time_channels_uncovered" => {
            "time was queried but no channel was covered"
        }
        "session.family_undetermined" | "coverage.undetermined" => {
            "no process read a covered time channel"
        }
        "attach.covered_since_joined" => {
            "every time channel used since the application joined the session followed the session clock - what it had read or begun before that did not"
        }
        "session.family_partial_children" => {
            "the session clock reached the processes listed as covered - the ones this app spawned without the hook ran on the real clock"
        }
        "session.family_uncovered_children" => {
            "no process read a covered time channel, and the ones this app spawned without the hook ran on the real clock"
        }
        "session.family_handed_to_copy" => {
            "the target most likely handed its work to a copy of itself running outside the session, on the real clock"
        }
        "chromium.contexts_covered" => "every JS context ran on the session clock",
        "chromium.contexts_partial" => "some JS contexts ran on the session clock, some could not be reached",
        "chromium.no_time_calls" => "the shim was installed, but the app called no JS time API",
        "chromium.no_contexts" => "no JS context could be shimmed",
        _ => "",
    }
}

/// English gloss for an error key the core emitted. Same contract as `describe_reason`: an unknown
/// key yields "" and the caller falls back to the raw key, so a core newer than this driver still
/// says something true rather than something invented.
///
/// Whose fault it is matters more here than anywhere else in the report. `core.hook_dll_missing` and
/// `session.control_failed` are OURS (a broken install, a broken session), `target.launch_failed` is
/// the target's, and `target.inject_failed` is genuinely ambiguous - which is exactly why the missing
/// DLL had to stop being reported as that one (R2-W3).
pub(crate) fn describe_error(key: &str) -> &'static str {
    match key {
        "core.hook_dll_missing" => {
            "chrono_hook.dll is missing next to chrono.exe - this Chrono Mock installation is incomplete"
        }
        "session.control_failed" => "the session's control memory could not be set up",
        "session.already_active" => "another Chrono Mock session is already running - one at a time",
        "target.launch_failed" => "the target application could not be started",
        "target.cwd_missing" => "the working directory asked for does not exist",
        "target.script_blocked" => {
            "Windows does not let this PowerShell script run (its execution policy), so nothing was started - pass --allow-script to start it in this session all the same, which changes no setting of this computer"
        }
        "target.script_blocked_by_group_policy" => {
            "Group Policy does not let this PowerShell script run, so nothing was started - no option of a session changes that, only whoever manages this computer can"
        }
        "target.powershell_missing" => {
            "PowerShell 7 (pwsh.exe) was not found on this computer, and the script asks for it or --powershell 7 does - install PowerShell 7, or pass --powershell 5 to run the script in Windows PowerShell 5.1"
        }
        "target.script_too_long" => {
            "the script is too long to read whole, so which PowerShell it needs is not known - pass --powershell 5 or --powershell 7 to say which one runs it"
        }
        "target.inject_failed" => "the hook could not be injected into the target",
        // The target's own start failed before the hook got its turn (R4-S6). Windows's error window is
        // kept off while the target loads, so each line says what to try next, as the GUI's texts for these
        // keys do, and the two whose error window would name a file or a function say how to see that name.
        "target.loader_dll_not_found" => {
            "the target could not start: Windows did not find a library (DLL) it needs (0xC0000135) - run it once without chrono and Windows names the file"
        }
        "target.loader_entry_missing" => {
            "the target could not start: a library (DLL) it loads lacks a function it needs, usually a different version (0xC0000139) - run it once without chrono and Windows names both"
        }
        "target.loader_bad_image" => {
            "the target could not start: a library (DLL) it needs is built for the other bitness or damaged (0xC000007B) - check that it starts without chrono from the same working directory"
        }
        "target.loader_init_failed" => {
            "the target could not start: a library (DLL) it loads at start-up failed to initialise (0xC0000142) - check that it starts without chrono"
        }
        "target.died_while_loading" => {
            "the target ended while Windows was still loading it - the code it ended with is on the chrono core line on stderr"
        }
        "target.bitness_mismatch" => {
            "the target runs at a different bitness than the copy of chrono.exe that started it - chrono runs a target from the copy of its own bitness, which ships beside it, so check that both copies are in place (extract the whole download again if one is missing), and if they are, the target runs at a different bitness than its file says"
        }
        "target.attach_failed" => "the target could not be attached to (Chromium/Electron, CDP)",
        k if k.starts_with("attach.") => describe_attach_refusal(k),
        k if k.starts_with("service.") => describe_service(k),
        "moment.invalid" => "the requested moment is not a valid date and time",
        // Both answer a start AND a jump, so neither says which of the two did not happen.
        "moment.out_of_range" => {
            "that date is outside the range a session can represent (years 1601 to 30828), so it was not used"
        }
        "time.bad_zone" => {
            "the time zone sent to the core is missing or outside the range it accepts (-14:59 to +14:59)"
        }
        "time.bad_mode" => "the requested time mode is not one this core knows",
        "time.scale_waits_alone" => {
            "scale_waits needs scale_duration - a time limit is kept on the clock that option speeds up, so alone it would change nothing"
        }
        "time.bad_multiplier" => "the requested speed is outside the range this core accepts",
        "protocol.version_mismatch" => "the client and the core speak different protocol versions",
        "protocol.no_command" | "protocol.bad_command" | "protocol.expected_start" => {
            "the core did not receive a usable start command"
        }
        // A rejected jump leaves the session running on the clock it had, so each says both halves:
        // what was refused, and that nothing moved.
        "moment.needs_calendar" => {
            "that jump counts business days, and a running session has no calendar - it was not made, so jump to a date instead or work the date out with chrono calc first"
        }
        "moment.unsupported_kind" => {
            "that jump named a kind of moment this core does not know, so it was not made and the clock stayed where it was"
        }
        // Two ways a command is dropped without ending anything, and two ways the command stream itself
        // ends. The difference is the whole point for the reader: the first pair leaves the session
        // running, the second pair is why it stopped.
        "protocol.bad_command_ignored" => {
            "the core received a line it could not read as a command and ignored it - the session went on"
        }
        "protocol.unsupported_command" => {
            "the core received a command it does not act on at that point and ignored it - the session went on"
        }
        "protocol.line_too_long" => {
            "a line sent to the core was longer than the protocol allows, so the core stopped reading commands and the session ended"
        }
        "protocol.stream_unreadable" => {
            "what was sent to the core was not text (not UTF-8), so the core stopped reading commands and the session ended"
        }
        // The fallback line `Event::to_ndjson` writes in place of an event it could not serialize, so
        // whichever event that was never arrived.
        "proto.serialize_failed" => "the core could not write one of its messages, so part of this report may be missing",
        _ => "",
    }
}

/// What the report says of a registry value the session set and could not take away. The same words
/// stand in `describe_warning` (a session that ran) and `describe_residue` (a start that never ran):
/// either way the value is still on the machine.
const POLICY_VALUE_LEFT: &str = "Chrono Mock could not remove the WebView2 option it set in the machine registry for this application - it is under HKLM\\SOFTWARE\\Policies\\Microsoft\\Edge\\WebView2\\AdditionalBrowserArguments, in a value named after the application's file, and it keeps a debugging port open for that application in every run until you delete it";

/// The words for a key of the Chromium session (`chromium.*`), also said of the pages an embedded
/// engine shares the mechanism with. Split from `describe_warning`, whose length is the workspace's
/// ceiling, so the keys of one mechanism stand together and the next one does not push it over.
fn describe_chromium_warning(key: &str) -> &'static str {
    match key {
        // Says what the port MEANS, not just that there is one. Chromium's debugging port listens on
        // loopback with no authentication, so for as long as the session runs, any other process on
        // this machine can attach to it and drive the app - read its pages, run JavaScript in it,
        // navigate it. That is a fact about the session the tester is entitled to before they point
        // this at something that matters, and the previous wording read as a note about tidiness.
        "chromium.launched_with_debug_port" => {
            "an Electron/Chromium app: launched with a remote-debugging port and a clean isolated profile, not your real one - while the session runs, any other local process can use that port to control the app"
        }
        "chromium.app_closed_before_audit" => {
            "the app closed before the audit could read final call counts - the coverage below may be incomplete"
        }
        "chromium.zone_is_host" => {
            "a page or worker of the app read this machine's time zone instead of the session's at some point, so a local time it showed could be off by the zone offset - the instant it read was still the session's"
        }
        // A session that outlives the program the tester named is a surprise unless it is explained
        // (R4-S18). Unlike `session.followed_family`, nothing but the debugging connection holds this
        // session, so the text makes no claim about helpers keeping it open.
        "chromium.followed_browser" => {
            "the target closed after handing the application over to another program, so the session went on with that program instead of ending with the target"
        }
        // R5-P6, accepted with the wave (R5-D45): a repeating timer takes a new speed from its next tick.
        "chromium.rate_change_affects_running_timers" => {
            "the speed changed in flight - the clock and new timers took it at once, a repeating timer from its next tick, and a one-time timer that was already waiting finished its wait at the old speed"
        }
        // R5-P6, R5-D7, accepted with the wave (R5-D45).
        "chromium.timer_rate_capped" => {
            "some timers would have to run more often than once every 4 ms at this speed - the browser does not run timers that often, so they ran slower than the chosen speed (the clock itself kept it)"
        }
        // R5-P5, R5-D47, R5-D48, accepted after the frame probe (R5-D49).
        "chromium.frames_unreached" => {
            "some frames inside a page were out of the session's reach - such a frame keeps the clock it started with (the real one, if it was there before the session), does not follow a jump or a change of speed, and its calls are not counted"
        }
        // Accepted by the owner before the code (R4/16, 2026-10-05), with the flag named in it.
        "chromium.background_timers_slowed" => {
            "a window of the app was hidden or minimised while time ran faster, and Chromium slows the timers of a hidden window to about once a second - its timers may have run slower than the session speed while it was hidden (start the session with --keep-background-timers to switch that off)"
        }
        // R4-S19, R4-D4: said rather than reached. The verdict speaks of the pages the audit sees.
        "chromium.main_process_uncovered" => {
            "this is an Electron app: its windows run on the session clock, but its main process (the Node.js part outside the windows) reads the real clock - a date it works out there, a reminder it schedules or a check it makes at start follows the real date and time"
        }
        "chromium.clock_move_missed" => {
            "a web page took a speed change or a jump late or not at all - usually because it was busy - so its clock stands apart from the session clock until the next jump, and reloading it may bring back an older one"
        }
        // R5-P7: covered from the moment the shim arrived, not from the context's start.
        "chromium.context_reached_running" => {
            "some pages or workers were already running when the session reached them - scripts they ran before that may have read the real clock, and a timer they set before keeps its real-time interval"
        }
        // R5-P20, R5-D8: the ceiling is the audit's, not the coverage's - the row this names is many.
        "chromium.contexts_pooled" => {
            "the application opened more than 256 web pages and workers - every one of them ran on the session clock, and the ones past the 256th are counted together in the last context row above"
        }
        // R5-F10, accepted with the slice before the code (R5-D60).
        "chromium.contexts_unread" => {
            "some pages or workers ended before the audit could read them (it reads once a second) - what they called is not in the counts"
        }
        // R5-F9, accepted with the slice before the code (R5-D60), moved in R5/5d.
        "chromium.engine_stamps_real" => {
            "a page read the time the browser stamps on animation frames and events (requestAnimationFrame, Event.timeStamp, document.timeline.currentTime) - those stamps run at real speed while performance.now runs at the session speed, so the two disagree"
        }
        "chromium.animations_real" => {
            "a page played CSS or Web Animations while the session ran faster - animations play at real speed, so they ran slower than the session clock"
        }
        _ => "",
    }
}

/// The words for a key about the session as a whole (`session.*`): how it ended, what it lasted for, and
/// what of the tester's environment it did not hand on to the application. Split from
/// `describe_warning` for the reason `describe_chromium_warning` is: its length is the workspace's
/// ceiling, and the third key here (R5-D3) would have pushed it over.
fn describe_session_warning(key: &str) -> &'static str {
    match key {
        // The session does not stop the application (docs/01 section 8.4), so the tester is left with
        // one that changed clocks under their hands. Says which way each clock went, because "back to
        // real time" alone reads as "the counters went back too" - and it was exactly that, a 316 s
        // step back at x60, that letting go used to do. The release sets the timers for their real length, and
        // the ones it cannot set are the exception that is named (ADR-36).
        "session.left_running" => {
            "the application was still running when the session ended, so it is back on the real date and time now - its tick counts and elapsed-time counters carry on at normal speed from where the session left them instead of jumping back, and timers it set while they were sped up have their real length again, except any that could not be set anew, which stay shortened until the application sets them again - a restart gives it a clean run on the real clock"
        }
        // Measured 2026-12-23: a console opened through the desktop shell ran on the real date and the
        // report said nothing about it (`chrono_mech::OutsideStarts`).
        "session.started_outside" => {
            "Windows started a program that belongs to this application during the session - through the desktop shell, as administrator, as a scheduled task or through Windows Management Instrumentation (WMI) - so the session could not follow it and it ran on the REAL clock; it is listed above by name. To test that program, start it with Chrono Mock directly"
        }
        // The question the line above answers, left open: said, because the report would otherwise read as
        // "there was none".
        "session.outside_search_failed" => {
            "the list of running programs could not be read when the session ended, so the session could not check whether Windows started a program of this application outside it - such a program runs on the real clock and would be missing from this report"
        }
        // A session that outlives the program the tester named is a surprise unless it is explained -
        // a launcher is the case it exists for, a helper that never ends is the case it warns about.
        "session.followed_family" => {
            "the target closed while programs it had started were still running on the session clock, so the session went on for them instead of ending with it - the programs listed under 'followed' are the ones it went on for, and one that keeps running after the application closes keeps the session open too"
        }
        // A member the core could not wait on used to count as ended, and the session could end under
        // it without a word (R5-D3). Said, not fixed: nothing this side of the process can watch it.
        "session.member_unwatchable" => {
            "some processes of this session could not be watched (access denied), so the session may have ended while they still ran - from then on they ran on the real clock"
        }
        // The one finding that says the session may have tested nothing, so it says what to do (ADR-4,
        // 2026-11-11). "Most likely": no process says what it handed on, the situation is what is read.
        "session.handed_to_copy" => {
            "the target ended without ever showing a window, and when it ended a copy of it was running outside the session - a single-instance application most likely handed its work to that copy, listed under 'copies', which runs on the real clock, so this session may not have tested anything - to test the program under the session, close every copy of it and start the session again"
        }
        // The same question left unanswered: said apart from a copy found, and with the same way out.
        "session.copy_search_failed" => {
            "the target ended without ever showing a window, and the process list could not be read, so the session could not check whether it handed its work to a copy of itself running outside the session - if the program did not open, close every copy of it and start the session again"
        }
        // The verdict is about the clock and stays what the family earned, but a crash under a verdict of
        // works read as a session that went well. The session may be the cause, and only a run without it
        // can tell.
        "session.target_crashed" => {
            "the application crashed - it ended with the code Windows gives a program stopped by an error it did not handle (the exit code is above) - the verdict speaks only of the clock it read until then - start it once without Chrono Mock to see whether it crashes there too"
        }
        // Said before the launch: the runtimes that read TZ take their zone from it before the system's,
        // so a TZ of the tester's own would have replaced the session zone in exactly those programs. It is
        // the tester's VALUE that was not passed: a program built on jiff does get TZ, the session's.
        "session.tz_variable_removed" => {
            "the value of TZ set in your environment was not passed to the application - the programs that read TZ (Python and other programs on the C runtime, MSYS2, Node.js) take their time zone from it, so it would have replaced the session zone - a program built on the Rust jiff crate gets the session zone in TZ instead, any other program gets no TZ - your own environment is unchanged, and the value left out is on stderr"
        }
        // Said before the launch, worded for the dry run as much as the report: the program the tester named
        // is not the one that runs, and the working folder may not be the one they are in.
        "session.squirrel_starter_skipped" => {
            "the program you chose is an installer's starter, which only starts the newest version of the application, kept beside it in a folder named app-<version>, and then closes - the session starts that program in its place, with the same arguments and in that folder unless you named a working folder, so the session reaches the application itself rather than the starter"
        }
        // ADR-28. Said for any program the variables are set for, because the session sets them, and with the
        // cost, which lasts as long as the application does. Said before the launch, so it promises no
        // coverage: the coverage says which processes joined. Worded for the dry run as much as the report.
        "session.gecko_sandbox_off" => {
            "the application is started with the variables that switch off the Gecko sandbox, as --no-gecko-sandbox asks, so the processes a Gecko application runs its pages and their scripts in can join the session - which of them did is what the session's coverage says - the application runs without that protection until it closes, so open only pages you trust in it"
        }
        // ADR-28. Said before anything runs, for a program known to be Gecko, with the way to change it.
        "session.gecko_pages_sandboxed" => {
            "this is a Gecko application, which runs its pages and their scripts in processes inside the Gecko sandbox, which the session cannot enter - the application follows the session clock, but its pages stay on the real clock, and the session lists those processes as not covered - for the pages to follow the session clock too, run the session with --no-gecko-sandbox, which switches the Gecko sandbox off for it"
        }
        // ADR-31. Said before anything runs, with both ways out, because the tester chose the rights the session has.
        "session.gecko_restarts_without_admin" => {
            "Chrono Mock runs as administrator, and this Gecko application, started that way, starts itself again without administrator rights, where the session cannot follow it, so the application runs on the real clock - start Chrono Mock without administrator rights, or add --no-deelevate to the arguments --args gives the application, which keeps it in the session, running as administrator, so open only pages you trust in it"
        }
        // ADR-26. Says what the tester sees and what to choose instead, because the cure is a choice of
        // offset or date, not anything in the application.
        "session.zone_unnamed" => {
            "the programs built on ICU (Node.js, Deno, Bun and others) cannot name the session's time zone at this offset on the date the session starts, so some of them show the right time without a time zone name and others show it in UTC - for them to name it, choose a whole-hour offset from -12:00 to +14:00, or the offset of a real Windows time zone without daylight saving time with the session starting on or after the date that zone took that offset (+05:30 from 1945-10-15, for example)"
        }
        // ADR-26. ICU read the zone of the borrowed name with its history, once, so the jump is what moved
        // those programs off the session's offset, and it cannot be undone while they run. The cure is the
        // date of the next jump.
        // ADR-27. The hook could not queue the call that has the C runtimes read the zone again, so a runtime
        // that read it while the program's libraries started keeps it. Whether one did cannot be seen.
        "session.c_runtime_zone_kept" => {
            "the application's C runtime could not be made to read the session's time zone again when it started, so if one of its libraries asked for the time while it loaded, the local time the application shows can follow this machine's time zone and daylight saving rules instead of the session's"
        }
        "session.jump_before_zone_name" => {
            "for the programs built on ICU (Node.js, Deno, Bun and others) to name the session's time zone, the session gave it the registry name of a real Windows time zone with the same offset, and a jump took the clock to a date before that zone had this offset - at such a date those programs can show the offset the real zone had then instead of the session's, so to keep the session's offset in them, jump only to dates on or after the date that zone took it (1945-10-15 for +05:30)"
        }
        _ => "",
    }
}

/// The words for what a session cannot change in the runtime the target is built on. Split from
/// `describe_warning` for the reason `describe_chromium_warning` is, its length.
fn describe_runtime_warning(key: &str) -> &'static str {
    match key {
        "runtime.python_monotonic_qpc" => {
            "this Python app measures time with perf_counter and monotonic - both use QueryPerformanceCounter on Python 3.13+, which is left real, so a timer built on them does not scale (time.time and the wall clock do)"
        }
        "runtime.python_perfcounter_qpc" => {
            "this Python app's perf_counter uses QueryPerformanceCounter, which is left real, so a perf_counter timer does not scale - on Python 3.13+ monotonic uses QPC too (time.time and the wall clock do scale)"
        }
        "runtime.dotnet_stopwatch_qpc" => {
            "this .NET app's Stopwatch uses QueryPerformanceCounter, which is left real, so a Stopwatch timer does not scale (DateTime does, and Environment.TickCount does with --scale-duration)"
        }
        "runtime.powershell_start_sleep_real" => {
            "Start-Sleep in this script takes its real time however fast the session runs, because PowerShell waits for it on a system object and those waits are left real (--scale-waits speeds them up) - [Threading.Thread]::Sleep(milliseconds) follows the session speed without it"
        }
        "runtime.java_nanotime_qpc" => {
            "this Java app's System.nanoTime uses QueryPerformanceCounter, which is left real, so a nanoTime timer does not scale (System.currentTimeMillis does)"
        }
        "runtime.javascript_date_qpc" => {
            "Node.js and Deno read the system clock once a minute and count the time in between with QueryPerformanceCounter, which is left real - so in a faster session the date moves at its normal pace and leaps ahead once a minute, and a jump ahead takes up to a minute to reach the program (--scale-qpc makes the date follow the speed, and the timers follow it with --scale-qpc and --scale-waits together)"
        }
        "runtime.unity_frame_time_qpc" => {
            "a Unity game: the engine moves the game on by QueryPerformanceCounter, which is left real, so the gameplay keeps its own speed however fast the session runs - --scale-qpc speeds it up (dates and times the game reads follow the session without it)"
        }
        // The one limit here that no coverage can lift, which is exactly why it has to be said.
        // Every other warning here is about a clock we did or did not reach - this one is about what the
        // target does with a clock it DID see: it refuses to take a step that large. The x20 is the engine's
        // default of a third of a second times 60 frames, and x19.8 is what was measured (2026-12-23).
        "runtime.unity_delta_time_capped" => {
            "a Unity game: the engine caps how far it moves the game on in a single frame (Time.maximumDeltaTime, a third of a second unless the game changes it), so the gameplay stops speeding up at about x20 when the game shows 60 frames a second, and at about x10 when it shows 30 - the wall clock, dates and timestamps still run at the speed of the session, and no amount of clock coverage raises that ceiling"
        }
        _ => "",
    }
}

/// English gloss for a warning key, with the key appended for traceability. An unknown key is
/// shown verbatim (honest fallback).
pub(crate) fn describe_warning(key: &str) -> String {
    let text = match key {
        // The coverage has a cost, so it is named - the same shape as the QPC opt-in's warning. winmm is
        // also the audio path, and the scheduler timeSetEvent stays untouched, so this is about a clock
        // being read, never about when sound is queued.
        "clock.timegettime_scaled_audio_may_shift" => {
            "the winmm clock timeGetTime is being scaled with the rest of the duration axis, so a target that paces itself from it follows the session - but a media application that positions audio from that clock may drift"
        }
        "inheritance.ntcreateuserprocess_child_maybe_uncovered" => {
            "a child spawned directly via NtCreateUserProcess may not be covered"
        }
        "inheritance.children_uncovered" => {
            "processes this app spawned ran on the REAL clock - the hook never got into them; they are listed above by name"
        }
        "embedded.web_engine_uncovered" => {
            "one of those is a Chromium renderer - the process web pages run in - so the pages hosted by that renderer read the real clock: a native session cannot reach a sandboxed renderer"
        }
        "embedded.web_engine_processes_uncovered" => {
            "those include processes of an embedded web engine (WebView2 or Qt WebEngine), so part of that engine ran on the real clock - whether its pages did could not be established, because no renderer was among the ones named"
        }
        // The embedded-engine channel (docs/09 section 12): the pages inside a natively hooked
        // application, reached through the engine's own debugging port.
        "embedded.web_engine_reached" => {
            "one of those is a Chromium renderer - the process web pages run in - and its pages were reached through the engine's debugging port and ran on the session clock (the context rows above) - the renderer's own native reads and the engine's helper processes ran on the real clock"
        }
        "embedded.debug_port_open" => {
            "a local debugging port was opened in this application's web engine for the session, which is how its pages were put on the session clock - it stays open to other programs on this computer for as long as the engine runs (the port is listed under the engines reached)"
        }
        // R5-B7, R5-D5: the environment of a process cannot be taken back, so a restart is the remedy.
        "embedded.variables_outlive_session" => {
            "the application is still running with the setting that makes Qt WebEngine open a debugging port - a web view it opens from now on opens that port too, reachable by other programs on this computer, until the application is restarted"
        }
        "embedded.engine_unreachable" => {
            "a web engine inside this application opened a debugging port and answered as one, but the session could not attach to it - its pages ran on the real clock"
        }
        "embedded.discovery_unavailable" => {
            "the session could not look for web engines inside this application (no loopback port to reserve, or the table of listening sockets could not be read), so any pages inside it ran on the real clock"
        }
        "embedded.qt_port_taken" => {
            "the port reserved for a Qt WebEngine debugging endpoint was held by something else by the time the engine would have bound it, so its pages could not be reached and ran on the real clock"
        }
        // Said only when a page READ another zone: every page is put on the session's zone, and the
        // shim in it checks the offset it reads (R4/16).
        "embedded.zone_is_host" => {
            "a page inside this application read this machine's time zone instead of the session's at some point, so a local time it showed could differ from the rest of the application, which reads the session zone"
        }

        "embedded.webview2_not_reached" => {
            "the application loaded WebView2, but the session never reached its web engine, so its pages may have run on the real clock"
        }
        "embedded.engine_outlives_session" => {
            "the application and its web engine are still running, and the engine keeps the settings the session gave it - a web view that another process of this application opens from now on may fail to open, until every window of the application is closed and it is started again"
        }
        // A child of the other bitness, which the hook cannot enter: it asks WebView2 without the session's
        // switches, and WebView2 refuses it a page in the browser that has them.
        "embedded.unfollowed_program_has_pages" => {
            "this application started a program that the session could not follow. If that program shows web pages too, they ran on the real clock, and one can fail to open while the application has a page of its own open. When that happens, run again with --no-embedded: every page then opens, on the real clock"
        }
        // Read from the browser's own command line by the hook, at the moment the page was opened (ADR-33).
        "embedded.engine_already_running" => {
            "a copy of this application was already running outside the session when it opened a web page, and WebView2 shares one web engine between the copies - so the page ran on the real clock. Close every copy of the application, wait a few seconds, and start it again with Chrono Mock"
        }
        "embedded.elevated_host" => {
            "Chrono Mock is running as administrator, so this application is too, and WebView2 then ignores the setting the session reaches its pages through - run again with --elevated-embedded, or run Chrono Mock without administrator rights"
        }
        // The one WebView2 value a session may write to the machine registry for an application that
        // runs as administrator (docs/09 section 12.19), and what became of it.
        "embedded.policy_value_removed" => {
            "Chrono Mock set a WebView2 option for this application in the machine registry for the session, so the pages of an application running as administrator could be reached, and removed it when the session ended"
        }
        "embedded.policy_value_left" => POLICY_VALUE_LEFT,
        "embedded.policy_value_recovered" => {
            "a WebView2 option set by an earlier Chrono Mock session that ended abruptly was still in the machine registry, and was removed before this session started"
        }
        "embedded.policy_value_stale" => {
            "a WebView2 option set by an earlier Chrono Mock session that ended abruptly is still in the machine registry, and it keeps a debugging port open for the application it names - run Chrono Mock as administrator with --elevated-embedded once to remove it, or delete the value under HKLM\\SOFTWARE\\Policies\\Microsoft\\Edge\\WebView2\\AdditionalBrowserArguments that contains --chrono-mock-session"
        }
        "embedded.policy_value_foreign" => {
            "the machine registry already has a WebView2 option for this application that Chrono Mock did not set, so it was left as it is - the session could reach the application's pages only if that option opens a debugging port"
        }
        "embedded.policy_not_written" => {
            "Chrono Mock could not set the WebView2 option that lets the session reach the pages of an application running as administrator (the reason is on stderr), so those pages ran on the real clock"
        }
        "embedded.policy_name_mismatch" => {
            "Chrono Mock set the WebView2 option for the program it started, but WebView2 was loaded by a different program, which the option does not apply to - start that program directly to reach its pages"
        }
        "coverage.pid_registry_full" => {
            "this session ran more processes than the audit can follow (4096) - the ones past that limit were still put on the session clock, but the audit could not check them, so they are missing from the process count and the channel lists below"
        }
        // Says what the verdict above it does NOT say. The verdict answers "did the substitution take
        // effect", and it can be `works` over an application that read its time somewhere we cannot
        // reach - straight out of the shared page, through a direct syscall, or off a server. The
        // channels are covered, the counts are simply all zero, and without this line a reader takes
        // the verdict for proof that their application ran on the fake date.
        // The only key here that names a channel OUT OF REACH rather than one deliberately left
        // real. It also has to say what DID reach the target, because half a substitution is the
        // confusing part: the date is the real one, rendered in the session's time zone.
        "runtime.go_wall_clock_unreachable" => {
            "this target was built with the Go toolchain, whose runtime reads the wall clock straight out of shared kernel memory instead of calling a function - so the date it sees is the REAL one and no hook can change that, while the session time zone DOES reach it, which makes the times it shows the real moment expressed in the session's zone"
        }
        "coverage.session_clock_never_read" => {
            "not one process in this session ever read a clock the session substitutes, so nothing the application did was driven by the fake date - the channels listed above are installed and working, they were never asked"
        }
        "time.fake_clock_clamped" => {
            "the fake clock reached the last date this build can represent (year 30828) and stood there for the rest of the session, so late readings are not the moments the rate would have produced"
        }
        // A separate line from the one above, because it is a separate axis reaching a separate limit.
        // The wall stops at the end of the FILETIME range - the monotonic axes stop when their elapsed
        // term fills an i64, which at the maximum speed is about ten days in.
        "time.duration_axis_clamped" => {
            "the monotonic counters (tick count, interrupt time, and QPC when scaled) reached the end of their range and stood there, so elapsed time inside the target stopped advancing even though the session went on"
        }
        // The session clock stands still while the machine sleeps (ADR-5), and the log says so (docs/01
        // section 3.0a). `warning_line` puts the length of the sleep in when the verdict carried it.
        "time.host_slept" => {
            "the computer slept during the session - the session clock stood still while it slept, as during a pause (sleep is never multiplied by the speed factor)"
        }
        k if k.starts_with("session.") => describe_session_warning(k),
        "embedded.pages_not_released" => {
            "a page inside the application did not confirm it was handed back to the real clock when the session ended, so it may keep the session date until it is reloaded or closed"
        }
        "embedded.zone_kept" => {
            "the application outlived the session, and some of its pages may still be on the session's time zone - asked after the session, they did not show this machine's time zone, so a local time they show can differ from the rest of the application by the zone offset until the application restarts"
        }
        "inheritance.child_not_injected" => {
            "a child process could not be covered and ran on the REAL clock - usually a child of the other bitness; the process count below is short by that many"
        }
        "source.network_at_start" => {
            "the target opened a network connection - it may read time from a server, which no local hook can cover"
        }
        // Says what it costs the READER, not what happened inside. The channels are covered and listed
        // like any other, so without this line their call counts read as totals when they are floors.
        // They are named in their own list above, because a runtime that loads winmm or ws2_32 brings
        // several at once and the old "a time channel" left the reader to guess which.
        "coverage.channel_installed_late" => {
            "the channels listed above as hooked only once their module loaded miss the calls made before that, so their counts are floors - and a scaled one made a single jump when it joined the session clock"
        }
        "attach.joined_running" => {
            "the application was already running when it joined the session: a date it had read and kept, its time zone if it had looked it up, and a wait or a timer it had begun stay as they were - start the application from Chrono Mock to cover it from its first moment"
        }
        k if k.starts_with("wait.") || k.starts_with("timer.") => describe_wait_warning(k),
        k if k.starts_with("chromium.") => describe_chromium_warning(k),
        k if k.starts_with("runtime.") => describe_runtime_warning(k),
        k if k.starts_with("service.") => describe_service(k),
        "qpc.scaled_render_may_distort" => {
            "QueryPerformanceCounter is being scaled (--scale-qpc), so a QPC-timed monotonic/elapsed clock accelerates - but a target that times its rendering or animation off QPC may look distorted"
        }
        _ => "",
    };
    if text.is_empty() {
        key.to_string()
    } else {
        format!("{text} ({key})")
    }
}

/// What became of a Windows service, or why it could not go into a session (ADR-40). Each stands after the
/// name of the service in a list, and alone at the head of a report.
pub(crate) fn describe_service(key: &str) -> &'static str {
    match key {
        "service.not_found" => "no service of this computer has that name",
        "service.need_missing" => "a service it needs is not installed, so Windows would not start it again",
        "service.circle" => "these services need each other in a circle, so there is no order to start them in",
        "service.plan_changed" => {
            "the services that would have to be restarted are not the ones you agreed to any more, so nothing was stopped - start again to see them"
        }
        "service.being_put_back" => {
            "the services of a session that was cut off are still being put back on the real clock, so nothing was stopped - wait a minute and try again"
        }
        "service.part_of_windows" => "the service is a part of Windows, and those stay on the real clock",
        "service.shares_process" => {
            "the service shares its process with others, and all of them would change their clock"
        }
        "service.protected" => "Windows protects the service from every other program, as it does with antivirus programs",
        "service.disabled" => {
            "the service is disabled, so Windows would not start it again - change its startup type in services.msc first"
        }
        "service.driver" => "it is a driver and not a program, so no session reaches it",
        "service.cannot_stop" => "the service says that it cannot be stopped, and it has to start again to join a session",
        "service.restricted" => {
            "Windows lets the service write only to what is set up for it alone, so it could not use the session clock"
        }
        "service.unreadable" => "Windows does not say how the service is set up, so it was left alone",
        "service.other_bitness" => {
            "the program of the service is 32-bit and the rest of the session 64-bit, or the other way round - a session takes one kind"
        }
        "service.paused" => "the service is paused - resume it or stop it first",
        "service.changing" => "the service is starting or stopping right now - wait a moment and try again",
        "service.not_allowed" => {
            "Windows does not let Chrono Mock stop and start the service - run Chrono Mock as administrator"
        }
        "service.gone" => "the service is not installed any more",
        "service.still_needed" => "a service that needs this one is still running, so Windows did not stop it",
        "service.runs_already" => {
            "something else started the service before the session could - try again"
        }
        "service.took_too_long" => "the service was not done in the time it was given",
        "service.ended" => "the service ended with a code",
        "service.ended_leaving" => {
            "the service gave up its start, but programs it had started still run, and it may not start again until they are gone - restart the computer, or end them in Task Manager if you know what they are"
        }
        "service.called_off" => "you ended the session before all services were in it",
        "service.failed" => "Windows could not do it",
        "service.no_guard" => {
            "the second process of Chrono Mock, which puts the services back if the session breaks off, could not be started - so nothing was stopped"
        }
        "service.no_library" => {
            "the folder the services would load Chrono Mock's library from could not be made - so nothing was stopped"
        }
        "service.chromium" => {
            "a browser or an application built on Electron cannot be in one session with Windows services - run the services without a target, or the application without --service"
        }
        "service.need_not_back" => "a service it needs could not be started again",
        "service.joined_late" => {
            "a service was on the session clock only some time after its program had started - a date it had read by then, its time zone if it had looked it up, and any wait it had begun stay on the real clock"
        }
        "service.off_clock" => {
            "a service was started again during the session and could not join it, so it ran on the REAL clock - the report names it under services"
        }
        "service.left_out" => {
            "something your services need stayed on the real clock, because it was not named - what comes from it carries the real date"
        }
        "service.not_back" => {
            "a Windows service is not the way it was before the session - the report names it under services, and services.msc can stop or start it"
        }
        _ => "",
    }
}

/// Why a running program could not be put on the session clock, and what to do about it. Nothing was done to
/// the program in any of these cases.
fn describe_attach_refusal(key: &str) -> &'static str {
    match key {
        "attach.gone" => "that program is not running any more, so there was nothing to join",
        "attach.replaced" => {
            "the program you chose has ended and another one now runs under its process number - it was left alone"
        }
        "attach.not_allowed" => {
            "Windows does not let Chrono Mock into that program, because it runs as administrator or under another account - run Chrono Mock as administrator and try again"
        }
        "attach.protected" => {
            "Windows protects that program from all others, as it does with antivirus programs, so no session can join it"
        }
        "attach.ours" => "that is Chrono Mock itself, or the program that started it - choose the application you are testing",
        "attach.part_of_windows" => {
            "that program is a part of Windows the whole computer depends on, so it is left alone - choose the application you are testing"
        }
        "attach.packaged" => {
            "that is an application from the Microsoft Store, or another one Windows keeps in a container, and a session cannot be seen from there"
        }
        "attach.earlier_session" => {
            "that program was in a session before and cannot join another one - close it, then start it again or let Chrono Mock start it"
        }
        "attach.chromium" => {
            "that program is a browser or is built on Electron, and those follow a session only when Chrono Mock starts them - close it and give Chrono Mock its .exe file"
        }
        _ => "",
    }
}

/// The words for the keys about waits and timers: what a session does to their length, and what that costs. Split
/// from `describe_warning` for the reason `describe_chromium_warning` is, its length being the workspace's
/// ceiling.
fn describe_wait_warning(key: &str) -> &'static str {
    match key {
        "wait.object_waits_not_scaled" => {
            "waits on system objects are left real, so an I/O or hardware timeout is not shortened - many timers of .NET, Python, Java and Node.js are such waits and keep their normal pace too (--scale-waits speeds them up)"
        }
        "wait.time_limits_scaled" => {
            "the time limits this application waits with run at the session speed (--scale-waits) - a disk, a server or another program still takes its normal time to answer, so the application may give up on it too early and report an error it would not report otherwise"
        }
        // The floor is coverage with a cost, so it is named like the other two opt-in costs above it.
        // Without this line the key itself reached the report, which is the raw-jargon shape the GUI
        // side had just been cleaned of.
        "wait.timeout_collapsed" => {
            "some waits were too short to divide by the full speed factor and ran at this tool's \
             shortest step (1 ms) instead - that part of the application did not accelerate"
        }
        "timer.interval_floored" => {
            "some timers were too short to divide by the full speed factor and fired at the shortest \
             interval allowed (10 ms for window timers, set by Windows, 1 ms for the others) - that part \
             of the application ran slower than the rest of the session"
        }
        // Sits next to the object-wait line on purpose: that one says an I/O timeout is not shortened,
        // and for a library that measures its own timeout from the tick count this one says otherwise.
        "wait.network_timeouts_scaled" => {
            "this application opened a network connection - a network library that measures its own \
             timeout from the tick count (WinHTTP, for one) follows the session speed, so a server slower \
             than that timeout divided by the speed makes a request fail"
        }
        "timer.multimedia_not_scaled" => "the multimedia timer (timeSetEvent) is observed but not scaled",
        // ADR-36: the hook sets running timers again at every jump and change of speed, and this names the
        // ones it could not.
        "timer.left_behind" => {
            "some of this application's timers were already running when the session jumped or changed speed, and they could not be set again - such a timer keeps the speed it was set at until the application sets it anew (to avoid it, start the session at the speed you want)"
        }
        "wait.thread_without_storage" => {
            "some waits or timers ran on a thread without thread-local storage - one Windows was ending, or one started without it - where this tool cannot tell an application's call from one Windows makes inside another, so it let them run at real speed and that part of the application did not accelerate"
        }
        _ => "",
    }
}

/// English text for a cleanup residue key from `ended.residue_keys`. Same shape as
/// `describe_warning`: a known key gets prose plus the key, an unknown one is printed literally
/// rather than swallowed, because a key we cannot name is still a mess we left (rule 6).
pub(crate) fn describe_residue(key: &str) -> String {
    let text = match key {
        "cleanup.chromium_profile_left" => {
            "the temporary Chromium profile could not be removed - delete it by hand if it lingers in your temp folder"
        }
        "cleanup.chromium_process_left" => {
            "Chrono Mock could not confirm that the browser it started had closed - if a process of it is still running, end it in Task Manager"
        }
        "embedded.policy_value_left" => POLICY_VALUE_LEFT,
        k => describe_service(k),
    };
    if text.is_empty() {
        key.to_string()
    } else {
        format!("{text} ({key})")
    }
}

/// What a vanish is suspected to be, by its reason key. A target that started a program the hook
/// could not enter and closed is a hand-off, not a single-instance application (ADR-16), and the
/// line that used to say "single-instance" for every vanish said it of that one too.
///
/// An unknown key yields "" like every other gloss here. The fallback used to be the single-instance
/// suspicion itself, so a reason added to a newer core would have been explained as that by an older
/// driver - an explanation the core never sent.
fn vanish_cause(reason_key: &str) -> &'static str {
    match reason_key {
        "target.single_instance_suspected" => "suspected single-instance app",
        "target.handed_off_uncovered" => {
            "it started a program the session could not enter, usually one of the other bitness, which runs on the real clock"
        }
        "target.crashed" => {
            "it crashed - it ended with the code Windows gives a program stopped by an error it did not handle (the exit code is below) - start it once without Chrono Mock to see whether it crashes there too"
        }
        "target.restarted_without_admin" => {
            "it started itself again without administrator rights, where the session cannot follow it, as a Gecko application started as administrator does - start Chrono Mock without administrator rights, or add --no-deelevate to the arguments --args gives the application, which keeps it in the session, running as administrator, so open only pages you trust in it"
        }
        _ => "",
    }
}

/// The cause and the key for the vanish line, or the key alone when this driver cannot name the cause.
/// Its own function so the branch does not land in `render_report`, which is at the shape ceiling.
pub(crate) fn vanish_detail(reason_key: &str) -> String {
    match vanish_cause(reason_key) {
        "" => reason_key.to_string(),
        cause => format!("{cause}: {reason_key}"),
    }
}
