//! Chrono Mock mechanism layer - the only place that touches the OS and the target process.
//!
//! [`prepare`] makes the session's control memory, works out its clock and its zone from the moment,
//! starts the target suspended, loads the hook into it before its entry point and reads back which
//! channels were covered. One thing of the target runs before the hook all the same (R4-N20, ADR-25): its
//! main thread starts the process, so the start-up code of its static imports (`DllMain`) and its TLS
//! callbacks read the real clock. The README says so under its limits.
//!
//! The modules, by what they answer:
//! - the session: `shared_clock` is its clock, in the block `block` makes, and `session` what lives on it.
//!   `prepare` and `inject` start a program on the clock, `attach` puts a running one on it and `access` lets
//!   its account in, `change_events` tells the processes that the clock changed, `lock` keeps the session the
//!   only one, `coverage` reads what the hook covered, `held` releases what a failed start leaves, `failure`
//!   words it
//! - its processes: `launch` with `batch`, `powershell`, `environment`, `stdio` and `job` starts them,
//!   `identity`, `tree` and `family` tell them apart, `newcomers` names the ones that others start,
//!   `handoff` and `ending` see to their end
//! - Windows services: `services` works out which go into a session together and in what order
//! - the target's first moments: `park` holds it before its entry point, `thread_start` tells whether it was
//!   still before it, `loader` reads how a load ended, `machine` tells its bitness
//! - this machine: `clocks`, `host_zone` and `zone_name`, `listeners`, `process_facts`, `execution_policy`,
//!   `policy` and `policy_value`, `frame_stats`
//!
//! The tool injects its OWN probes on the host - injecting into third-party or system processes stays on
//! the VM or requires explicit consent.

mod access;
mod attach;
mod batch;
mod block;
mod case;
mod change_events;
mod clocks;
mod coverage;
mod ending;
mod environment;
mod execution_policy;
mod failure;
mod folders;
mod family;
mod frame_stats;
mod handoff;
mod held;
mod host_zone;
mod identity;
mod inject;
mod job;
mod launch;
mod listeners;
mod loader;
mod lock;
mod machine;
mod newcomers;
mod outside;
mod park;
mod policy_value;
mod powershell;
mod prepare;
mod process_facts;
mod quoting;
mod running;
#[cfg(test)]
mod search;
pub mod services;
mod session;
mod shared_clock;
mod stdio;
mod thread_start;
mod tree;
mod zone_name;

pub use chrono_ctl::engine;
pub use attach::{attach, attach_on, Running};
pub use batch::{batch_launch_problem, is_batch_script};
pub use block::Reclaimed;
pub use clocks::{host_tz_bias_min, slept_since_boot, unbiased_interrupt_time};
pub use ending::FamilyEnd;
pub use environment::{current_environment, environment_block, EnvChange};
pub use execution_policy::{policy_in_force, seven_settings_files, ExecutionPolicy, PolicyInForce, SevenSettings};
pub use family::FamilyMember;
pub use failure::{AttachRefusal, PrepareError};
pub use handoff::RunningCopy;
pub use host_zone::{host_zone_name, host_zone_sample, ZoneSample};
pub use identity::{name_unhooked, process_created_at, process_is_alive, process_parent, UncoveredChild};
pub use job::ends_with_its_starter;
pub use launch::{launch_plain, PlainChild, Target};
pub use listeners::{listening_sockets, Listener, ListenerTable, IPV4_ANY_ADDR, IPV4_LOOPBACK_ADDR};
pub use machine::{machine_of, native_machine};
pub use outside::{ApplicationFolders, OutsideStarts, StartedOutside};
pub use policy_value::{
    recover_stale, set_for_session, stale_value_present, PolicyRemoval, PolicySet, PolicyValue, Recovery,
};
pub use powershell::{is_powershell_script, powershell_program, PowerShell, ScriptStart};
pub use prepare::{prepare, prepare_on, Prepared};
pub use process_facts::{
    process_elevated, process_has_any_module, process_has_module, process_image_name, process_image_path, ModuleProbe,
};
pub use running::{running_programs, RunningProgram};
pub use session::Session;
pub use shared_clock::{project_fake_ft, SessionState, SharedClock};
pub use stdio::TargetStdio;
pub use tree::{descendants_of, family_of, program_name, programs_named};

#[cfg(test)]
mod tests {
    /// The random half of what a target is handed, each read back by the system itself rather than by
    /// anything of this crate's. The command line: whatever the path and the arguments hold, a program
    /// reads back exactly what it was started with, read by `CommandLineToArgvW`, the rule a C runtime
    /// parses its command line by (P9). The clock: the moment a session reports is the one Windows shows
    /// the target for it.
    mod properties {
        use proptest::prelude::*;
        use proptest::sample::select;

        #[cfg_attr(target_arch = "x86", link(name = "shell32", kind = "raw-dylib", import_name_type = "undecorated"))]
        #[cfg_attr(not(target_arch = "x86"), link(name = "shell32", kind = "raw-dylib"))]
        unsafe extern "system" {
            fn CommandLineToArgvW(line: *const u16, count: *mut i32) -> *mut *mut u16;
        }

        /// The arguments `CommandLineToArgvW` reads out of a zero-terminated command line, the program first.
        fn argv(line: &[u16]) -> Vec<String> {
            assert_eq!(line.last(), Some(&0), "a command line ends in a zero");
            let mut count = 0i32;
            // SAFETY: the line ends in a zero, every argument is copied out before the array is let go,
            // and each one the call returns ends in a zero of its own.
            unsafe {
                let array = CommandLineToArgvW(line.as_ptr(), &raw mut count);
                assert!(!array.is_null(), "CommandLineToArgvW read nothing");
                let read = (0..usize::try_from(count).unwrap())
                    .map(|i| {
                        let arg = *array.add(i);
                        let length = (0..).take_while(|&j| *arg.add(j) != 0).count();
                        String::from_utf16(std::slice::from_raw_parts(arg, length)).expect("the arguments are text")
                    })
                    .collect();
                let _ = windows::Win32::Foundation::LocalFree(Some(windows::Win32::Foundation::HLOCAL(array.cast())));
                read
            }
        }

        /// Where a path starts: a drive in either case, a share, a verbatim drive, nothing, the current folder.
        const ROOTS: [&str; 6] = ["C:\\", "c:\\", "\\\\server\\share\\", "\\\\?\\C:\\", "", ".\\"];
        /// Pieces of the names Windows takes, with every mark a command line might take for its own.
        const NAME_PIECES: [&str; 20] = [
            "app", "My App", "R&D", "50%", "a^b", "wow!", "it's", "(x86)", "a;b", "a=b", "a,b", "v1.2", "zażółć", "日本", "😀",
            " ", "  ", "-", "#", "~1",
        ];
        const SEPARATORS: [&str; 2] = ["\\", "\\\\"];
        const EXTENSIONS: [&str; 5] = [".exe", ".EXE", ".com", "", ".exe.exe"];
        /// Pieces of an argument: each separator a parser might split on, the quote, runs of one to three
        /// backslashes (before a quote, before the end, before a letter and before a space, by what follows
        /// them), and the marks of a shell.
        const ARG_PIECES: [&str; 28] = [
            "a", "word", " ", "\t", "\n", "\u{b}", "\r", "\"", "\\", "\\\\", "\\\\\\", "\\\"", "\u{3000}", "\u{a0}", "^", "&", "|",
            "<", ">", "%", "!", "=", "zażółć", "日本", "😀", "'", "\u{1}", "\u{7f}",
        ];

        fn joined(pieces: &'static [&'static str], count: std::ops::Range<usize>) -> impl Strategy<Value = String> {
            proptest::collection::vec(select(pieces), count).prop_map(|pieces| pieces.concat())
        }

        /// A program path: a root, up to three folders and a file name, never ending in a backslash and
        /// never holding a quote - no file of a program is named either way.
        fn program() -> impl Strategy<Value = String> {
            let folder = (joined(&NAME_PIECES, 1..4), select(SEPARATORS.to_vec())).prop_map(|(name, sep)| format!("{name}{sep}"));
            (select(ROOTS.to_vec()), proptest::collection::vec(folder, 0..4), joined(&NAME_PIECES, 1..4), select(EXTENSIONS.to_vec()))
                .prop_map(|(root, folders, file, extension)| format!("{root}{}{file}{extension}", folders.concat()))
        }

        /// Where a zero character goes, when one does.
        #[derive(Debug, Clone, Copy)]
        enum Zero {
            Path,
            Folder,
            Argument(usize),
        }

        fn with_zero(text: &str, at: usize) -> String {
            let at = text.char_indices().map(|(i, _)| i).chain([text.len()]).nth(at % (text.chars().count() + 1)).unwrap();
            format!("{}\0{}", &text[..at], &text[at..])
        }

        proptest! {
            /// A program reads back its path and every argument, in order and unchanged - an empty one, one
            /// with spaces, quotes or backslashes before a quote included. A zero character, which would cut
            /// the line short, is refused before anything starts, naming where it stood (R4-N16).
            #[test]
            fn a_program_reads_back_the_arguments_it_was_started_with(
                path in program(),
                args in proptest::collection::vec(joined(&ARG_PIECES, 0..6), 0..5),
                folder in proptest::option::of(Just("C:\\work".to_string())),
                zero in proptest::option::weighted(0.15, prop_oneof![
                    Just(Zero::Path), Just(Zero::Folder), (0usize..5).prop_map(Zero::Argument),
                ]),
                at in any::<usize>(),
            ) {
                let (mut path, mut args, mut folder) = (path, args, folder);
                let place = match zero {
                    Some(Zero::Path) => { path = with_zero(&path, at); Some("the target path") }
                    Some(Zero::Folder) => { folder = Some(with_zero("C:\\work", at)); Some("the working folder") }
                    Some(Zero::Argument(i)) if !args.is_empty() => {
                        let i = i % args.len();
                        args[i] = with_zero(&args[i], at);
                        Some("the argument")
                    }
                    _ => None,
                };
                let target = crate::Target {
                    path: &path, args: &args, cwd: folder.as_deref(), env: &[], stdio: crate::TargetStdio::Shared,
                    script: crate::ScriptStart::default(),
                };
                let line = crate::launch::launch_line(&target);
                if let Some(place) = place {
                    let refusal = line.expect_err("a zero character is refused");
                    prop_assert!(refusal.starts_with(place) && refusal.contains("zero character"), "{}", refusal);
                    return Ok(());
                }
                let (application, line) = line.expect("a line without a zero character");
                prop_assert_eq!(String::from_utf16(&application[..application.len() - 1]).unwrap(), path.clone());
                let read = argv(&line);
                prop_assert_eq!(&read[0], &path, "the program's own name, in {:?}", String::from_utf16_lossy(&line));
                prop_assert_eq!(&read[1..], &args[..], "the arguments, in {:?}", String::from_utf16_lossy(&line));
            }

            /// The moment a session reports - in UTC and in its zone - is the one Windows shows the target
            /// for the same fake FILETIME, through `GetSystemTime` and through `GetLocalTime`, which takes
            /// the zone bias off first. And what the session reports reads back as the same second, as a
            /// jump to it would. For every instant a session clock takes and every zone it accepts, the end
            /// of the range included, where the clamp keeps a zone of headroom for exactly this (R2-X7).
            #[test]
            fn the_session_reports_the_moment_its_target_reads(ticks in instant(), bias in zone_bias()) {
                // A moment the session takes: at or after 1601 as local time in its zone too (R4-S7d).
                let ticks = ticks.max(i64::from(bias.max(0)) * 600_000_000);
                prop_assert!(chrono_core::instant_in_session_range(ticks, bias), "{} in a zone {} minutes off", ticks, bias);
                prop_assert_eq!(windows_reads(ticks), Some(chronomock::filetime_utc_to_wall(ticks, 0)), "UTC of {}", ticks);
                // The hook's own arithmetic for the local channels, and the one `chrono-ctl` keeps for the
                // FILETIME ones (`shift_filetime`).
                let local = ticks - i64::from(bias) * 600_000_000;
                prop_assert_eq!(chrono_ctl::shift_ticks_by_bias(ticks, bias, false), Some(local));
                let reported = chronomock::filetime_utc_to_wall(ticks, bias);
                prop_assert_eq!(windows_reads(local), Some(reported.clone()), "{} in a zone {} minutes off", ticks, bias);
                let whole = ticks - ticks % 10_000_000;
                let moment = chrono_core::Moment { local: reported, tz_bias_min: Some(bias) };
                prop_assert_eq!(chrono_core::moment_to_filetime_utc(&moment), Ok(whole));
                prop_assert_eq!(chrono_core::session_instant(&moment), Ok((whole, bias)));
            }
        }

        /// What Windows shows for a FILETIME, written the way a session report writes a moment: the
        /// conversion `GetSystemTime` and `GetLocalTime` hand the target through in the hook.
        fn windows_reads(ticks: i64) -> Option<String> {
            use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
            let file = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
            let mut st = SYSTEMTIME::default();
            // SAFETY: both structures are owned here.
            unsafe { windows::Win32::System::Time::FileTimeToSystemTime(&file, &mut st) }.ok()?;
            Some(format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}", st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond))
        }

        /// A FILETIME a session clock holds: an edge of the calendar as Windows counts it, either end of the
        /// range, or anything. The edges are the first instant of 1601, the leap day of a leap year, the
        /// last of February and the first of March in century years that are not leap years (1700, 1800,
        /// 1900, 2100) and in one that is (2000), the end of 32-bit Unix time, the last year of four digits
        /// and the last whole year a SYSTEMTIME holds - each at the first, a middle or the last second of
        /// the day, and the first, one or the last tick of that second.
        fn instant() -> impl Strategy<Value = i64> {
            let dates: Vec<(u16, u16, u16)> = vec![
                (1601, 1, 1), (1604, 2, 29), (1700, 2, 28), (1700, 3, 1), (1800, 2, 28), (1900, 2, 28), (1900, 3, 1),
                (2000, 2, 29), (2038, 1, 19), (2100, 2, 28), (2100, 3, 1), (9999, 12, 31), (30827, 12, 31),
            ];
            let edge = (select(dates), select(vec![(0u16, 0u16, 0u16), (3, 14, 7), (23, 59, 59)]), select(vec![0i64, 1, 9_999_999]))
                .prop_map(|((year, month, day), (hour, minute, second), tick)| {
                    let st = windows::Win32::Foundation::SYSTEMTIME {
                        wYear: year, wMonth: month, wDay: day, wHour: hour, wMinute: minute, wSecond: second, ..Default::default()
                    };
                    let mut file = windows::Win32::Foundation::FILETIME::default();
                    // SAFETY: both structures are owned here.
                    unsafe { windows::Win32::System::Time::SystemTimeToFileTime(&st, &mut file) }.expect("a date of Windows's own range");
                    let ticks = ((u64::from(file.dwHighDateTime) << 32) | u64::from(file.dwLowDateTime)) as i64;
                    ticks + tick
                });
            let top = chrono_ctl::FAKE_WALL_MAX;
            prop_oneof![2 => edge, 1 => select(vec![0, top - 10_000_000, top - 1, top]), 3 => 0..=top]
        }

        /// A session zone: either end of the band, the hour offsets most tested, a minute either side of
        /// UTC, or anything the band holds.
        fn zone_bias() -> impl Strategy<Value = i32> {
            let band = chronomock::ZONE_BIAS_MAX_MIN;
            prop_oneof![1 => select(vec![-band, -840, -60, -1, 0, 1, 60, 300, band]), 1 => -band..=band]
        }
    }
}
