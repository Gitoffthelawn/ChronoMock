//! What the target's own files say about it before the session starts: some runtimes read elapsed time from a
//! counter this tool leaves alone by default (ADR-2), and one engine caps its own step. Saying so up front is
//! the honest alternative to a report that looks fine and is not.

use std::ffi::OsStr;

/// Statically detect what the target is built on and warn about the limits that follow from it. Two
/// families today: a language runtime whose monotonic/elapsed clocks stand on QueryPerformanceCounter,
/// which is left real by default (ADR-2) and so does not scale, and a game engine that caps its own
/// simulation step, which no amount of clock coverage can lift. This reads file NAMES beside the target
/// (and its PyInstaller `_internal/` folder) plus bounded reads of the target's own executable (`pe`:
/// Go build info, the marks a .NET build leaves in the file): no QPC hook (ADR-2 holds), no process
/// inspection. Best-effort: a runtime unpacked at runtime (PyInstaller onefile), a `java -jar` launch,
/// a NativeAOT build published with `DebuggerSupport` off that also exports functions of its own, or
/// a launcher that starts the real binary from another folder is not caught here, and a false
/// positive only adds a "may not scale" note, never a false verdict (rules 4, 6).
pub(crate) fn detect_runtime_warnings(target_path: &std::path::Path, scale_qpc: bool) -> Vec<String> {
    let mut keys = fingerprint_target(target_path);

    if scale_qpc {
        // Under --scale-qpc the QPC axis IS scaled (A1), so a "monotonic/elapsed does not scale" warning
        // would be WRONG (B1 suppressed - it would contradict the feature). The render caution takes its
        // place: scaling QPC can distort a target that times its rendering off it, which is the risk ADR-2
        // guarded against, and it holds for any target rather than for a fingerprint.
        //
        // Dropping that FAMILY is not the same as dropping the fingerprint, and until now it was: this
        // function returned early, so everything else it had learned about the target went with it. The
        // target most likely to be run with --scale-qpc is a game, and a game is exactly the one the
        // engine warning below is for, so the warning reached the target that needs it least often.
        //
        // The two things to say of a Unity game trade places here. With the counter left real its gameplay
        // does not speed up at all, so the engine's ceiling is worth a word only once it does.
        if keys.iter().any(|k| k == "runtime.unity_frame_time_qpc") {
            keys.push("runtime.unity_delta_time_capped".to_string());
        }
        keys.retain(|k| !is_qpc_axis_warning(k));
        keys.insert(0, "qpc.scaled_render_may_distort".to_string());
    }

    keys
}

/// Whether a key belongs to the "this runtime reads elapsed time from QPC, which is left real" family -
/// the one `--scale-qpc` makes untrue. Spelled out rather than pattern-matched on the key text, because a
/// prefix rule would quietly swallow the next warning that happens to be named like these.
fn is_qpc_axis_warning(key: &str) -> bool {
    matches!(
        key,
        "runtime.python_monotonic_qpc"
            | "runtime.python_perfcounter_qpc"
            | "runtime.dotnet_stopwatch_qpc"
            | "runtime.java_nanotime_qpc"
            | "runtime.javascript_date_qpc"
            | "runtime.unity_frame_time_qpc"
    )
}

/// The folders whose files say something about the target: its own, and PyInstaller's `_internal/`
/// inside it. A bare name has an EMPTY parent rather than none - `Path::new("game.exe").parent()` is
/// `Some("")` - and `read_dir("")` fails, which read as "no runtime files" for the commonest way to
/// name a target: measured, `chrono run game.exe --dry-run` beside a `jvm.dll` warned of nothing, and
/// the same file by full path warned of Java (R4-S13). A bare name is started from the current
/// directory (`CreateProcessW` does not search for `lpApplicationName`), so that is the folder read.
fn dirs_beside(target_path: &std::path::Path) -> Vec<std::path::PathBuf> {
    let Some(parent) = target_path.parent() else {
        return Vec::new();
    };
    let parent = if parent.as_os_str().is_empty() { std::path::Path::new(".") } else { parent };
    vec![parent.to_path_buf(), parent.join("_internal")]
}

/// Everything the target's files say about it, independent of the session's flags. One walk of each
/// directory, never one per family: `read_dir` on Windows does not stat its entries (`FindNextFile`
/// hands back the name with the attributes), which is why this costs 0,2 ms on a real target folder and
/// is worth keeping to a single pass. The two looks inside the executable itself live in `pe`.
fn fingerprint_target(target_path: &std::path::Path) -> Vec<String> {
    fn add(keys: &mut Vec<String>, key: &str) {
        if !keys.iter().any(|k| k == key) {
            keys.push(key.to_string());
        }
    }

    let mut keys: Vec<String> = Vec::new();

    // First, because it is the only entry here that says a channel is OUT OF REACH rather than
    // merely left real. The others caution about an axis we chose not to scale - this one is a
    // clock we cannot touch at all.
    if crate::pe::is_go_binary(target_path) {
        add(&mut keys, "runtime.go_wall_clock_unreachable");
    }

    // A .NET executable that leaves no runtime file beside it for the loop below to find: NativeAOT,
    // any apphost including a framework-dependent single file, and .NET Framework, whose runtime lives
    // in the Windows directory. Its Stopwatch reads QPC all the same - in .NET the class lives in the
    // shared part of CoreLib, and in .NET Framework it calls QueryPerformanceCounter directly.
    if crate::pe::is_dotnet_executable(target_path) {
        add(&mut keys, "runtime.dotnet_stopwatch_qpc");
    }

    // PowerShell runs on .NET, both of them, and a script that times something reads `Stopwatch`.
    if chrono_mech::is_powershell_script(target_path) {
        add(&mut keys, "runtime.dotnet_stopwatch_qpc");
    }

    // The target executable's own name is a strong signal - a plain interpreter launcher, or the .NET
    // host that runs `dotnet app.dll` with the shared runtime, which sits nowhere near it on disk.
    if let Some(name) = target_path.file_name().and_then(OsStr::to_str) {
        match name.to_ascii_lowercase().as_str() {
            "python.exe" | "pythonw.exe" => add(&mut keys, "runtime.python_perfcounter_qpc"),
            "java.exe" | "javaw.exe" => add(&mut keys, "runtime.java_nanotime_qpc"),
            // Both run on V8, which on Windows reads the system clock once a minute and adds QPC to it in
            // between. Measured 2026-12-24, Node 26.15 and Deno 2.4: at x60 the date ran at x1 and leapt an
            // hour once a minute, and a jump ahead reached it at the end of that minute.
            "node.exe" | "deno.exe" => add(&mut keys, "runtime.javascript_date_qpc"),
            "dotnet.exe" => add(&mut keys, "runtime.dotnet_stopwatch_qpc"),
            _ => {}
        }
    }

    // Runtime DLLs and manifests shipped beside the exe, and in PyInstaller's `_internal/` folder.
    for dir in dirs_beside(target_path) {
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(_) => continue, // a missing _internal/ is normal, not an error
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_str().map(str::to_ascii_lowercase);
            if let Some(key) = name.as_deref().and_then(runtime_of_file) {
                add(&mut keys, key);
            }
        }
    }

    // A PyInstaller bundle ships BOTH python3.dll (stable ABI, version unknown) and python3XX.dll, so
    // both python keys can fire. The monotonic warning already names perf_counter, so drop the narrower
    // perf_counter-only key when the monotonic one is present - one clear warning, not two overlapping.
    if keys.iter().any(|k| k == "runtime.python_monotonic_qpc") {
        keys.retain(|k| k != "runtime.python_perfcounter_qpc");
    }

    keys
}

/// The warning a file beside the target stands for, by its name in lower case.
fn runtime_of_file(name: &str) -> Option<&'static str> {
    if let Some(minor) = python_dll_minor(name) {
        // Python 3.13+ moved monotonic onto QPC too (CPython PR 116781) - earlier, only perf_counter is on
        // QPC and monotonic (GetTickCount64) still scales under --scale-duration, the flag every duration
        // clock off QPC needs.
        return Some(if minor >= 13 { "runtime.python_monotonic_qpc" } else { "runtime.python_perfcounter_qpc" });
    }
    match name {
        "python3.dll" | "python.dll" => Some("runtime.python_perfcounter_qpc"), // stable-ABI dll, version unknown
        "coreclr.dll" | "clr.dll" => Some("runtime.dotnet_stopwatch_qpc"),
        _ if name.ends_with(".deps.json") => Some("runtime.dotnet_stopwatch_qpc"),
        "jvm.dll" => Some("runtime.java_nanotime_qpc"),
        // The engine ships as this one file beside the player executable, in both scripting backends, and it
        // is the marker our own import scan already leaned on. The ENGINE is named here for the same reason
        // .NET and Java are above: the warning is about that runtime's own clock behaviour, and a warning
        // that will not say which runtime cannot be acted on. No tested application is ever named
        // (untouchable rules 5 and 26). It counts its frames on QPC, so without --scale-qpc the gameplay stays
        // at its own speed whatever else is scaled (measured 2026-12-23, Unity 2022.3 and 6000.0).
        "unityplayer.dll" => Some("runtime.unity_frame_time_qpc"),
        _ => None,
    }
}

/// Parse the CPython minor version from a versioned dll name: "python314.dll" -> Some(14), "python39.dll"
/// -> Some(9). Returns None for "python3.dll" (stable ABI, no minor) or any non-matching name.
pub(crate) fn python_dll_minor(name: &str) -> Option<u32> {
    let rest = name.strip_prefix("python3").and_then(|s| s.strip_suffix(".dll"))?;
    if rest.is_empty() {
        return None; // "python3.dll" - stable ABI, minor unknown
    }
    rest.parse::<u32>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::unique_temp_dir;

    /// A bare name is looked up in the current directory, where the session starts it - its empty
    /// parent used to make the look fail and say nothing about the runtime (R4-S13).
    #[test]
    fn a_bare_target_name_is_fingerprinted_in_the_current_directory() {
        use std::path::{Path, PathBuf};
        let here = Path::new(".");
        assert_eq!(dirs_beside(Path::new("game.exe")), vec![here.to_path_buf(), here.join("_internal")]);
        assert_eq!(
            dirs_beside(Path::new(r"C:\games\game.exe")),
            vec![PathBuf::from(r"C:\games"), PathBuf::from(r"C:\games\_internal")]
        );
        assert!(dirs_beside(Path::new(r"C:\")).is_empty(), "a root has no folder beside it to read");
    }

    #[test]
    fn python_dll_minor_parses_versioned_names() {
        assert_eq!(python_dll_minor("python314.dll"), Some(14));
        assert_eq!(python_dll_minor("python313.dll"), Some(13));
        assert_eq!(python_dll_minor("python39.dll"), Some(9));
        assert_eq!(python_dll_minor("python3.dll"), None); // stable ABI, no minor
        assert_eq!(python_dll_minor("python.dll"), None);
        assert_eq!(python_dll_minor("kernel32.dll"), None);
    }

    #[test]
    fn detect_runtime_flags_python_313_plus_monotonic() {
        // PyInstaller onedir ships BOTH python3.dll (stable ABI) and python3XX.dll, exactly like the real
        // BeanNetworkTester bundle. Python 3.14 -> monotonic warning, and the narrower perf_counter-only
        // key (from python3.dll) is dropped so there is one clear warning, not two overlapping ones.
        let dir = unique_temp_dir("chrono-rt-py313");
        std::fs::create_dir_all(dir.join("_internal")).unwrap();
        std::fs::write(dir.join("_internal").join("python3.dll"), b"").unwrap();
        std::fs::write(dir.join("_internal").join("python314.dll"), b"").unwrap();
        let target = dir.join("App.exe");
        std::fs::write(&target, b"").unwrap();

        let keys = detect_runtime_warnings(&target, false);
        assert!(keys.iter().any(|k| k == "runtime.python_monotonic_qpc"));
        assert!(!keys.iter().any(|k| k == "runtime.python_perfcounter_qpc"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn detect_runtime_flags_python_312_perfcounter_only() {
        // Python 3.12: only perf_counter is on QPC - monotonic (GetTickCount64) still scales under
        // --scale-duration.
        let dir = unique_temp_dir("chrono-rt-py312");
        std::fs::create_dir_all(dir.join("_internal")).unwrap();
        std::fs::write(dir.join("_internal").join("python312.dll"), b"").unwrap();
        let target = dir.join("App.exe");
        std::fs::write(&target, b"").unwrap();

        let keys = detect_runtime_warnings(&target, false);
        assert!(keys.iter().any(|k| k == "runtime.python_perfcounter_qpc"));
        assert!(!keys.iter().any(|k| k == "runtime.python_monotonic_qpc"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn detect_runtime_flags_dotnet_java_and_stays_silent_on_native() {
        // .NET via a sibling manifest.
        let net = unique_temp_dir("chrono-rt-net");
        std::fs::create_dir_all(&net).unwrap();
        std::fs::write(net.join("App.deps.json"), b"{}").unwrap();
        let net_target = net.join("App.exe");
        std::fs::write(&net_target, b"").unwrap();
        assert!(detect_runtime_warnings(&net_target, false).iter().any(|k| k == "runtime.dotnet_stopwatch_qpc"));
        std::fs::remove_dir_all(&net).ok();

        // Java via the target exe name (a plain launcher).
        let java = unique_temp_dir("chrono-rt-java");
        std::fs::create_dir_all(&java).unwrap();
        let java_target = java.join("java.exe");
        std::fs::write(&java_target, b"").unwrap();
        assert!(detect_runtime_warnings(&java_target, false).iter().any(|k| k == "runtime.java_nanotime_qpc"));
        std::fs::remove_dir_all(&java).ok();

        // A native target with no runtime markers gets no warning (honest silence, rule 4).
        let native = unique_temp_dir("chrono-rt-native");
        std::fs::create_dir_all(&native).unwrap();
        let native_target = native.join("Native.exe");
        std::fs::write(&native_target, b"").unwrap();
        assert!(detect_runtime_warnings(&native_target, false).is_empty());
        std::fs::remove_dir_all(&native).ok();
    }

    #[test]
    fn a_javascript_runtime_is_told_from_its_name_and_its_date_follows_with_the_counter() {
        for name in ["node.exe", "Deno.EXE"] {
            let target = std::path::Path::new("C:/nowhere").join(name);
            assert_eq!(detect_runtime_warnings(&target, false), ["runtime.javascript_date_qpc"]);
            assert_eq!(detect_runtime_warnings(&target, true), ["qpc.scaled_render_may_distort"]);
        }
    }

    #[test]
    fn scale_qpc_replaces_runtime_warning_with_a_render_caution() {
        // A2: under --scale-qpc the QPC axis scales, so the "does not scale" warning would be wrong. Even a
        // Python target that would otherwise get runtime.python_monotonic_qpc gets ONLY the render caution.
        let dir = unique_temp_dir("chrono-rt-qpc");
        std::fs::create_dir_all(dir.join("_internal")).unwrap();
        std::fs::write(dir.join("_internal").join("python314.dll"), b"").unwrap();
        let target = dir.join("App.exe");
        std::fs::write(&target, b"").unwrap();

        let keys = detect_runtime_warnings(&target, true);
        assert_eq!(keys, vec!["qpc.scaled_render_may_distort".to_string()]);
        assert!(!keys.iter().any(|k| k == "runtime.python_monotonic_qpc"));

        // And a native target under --scale-qpc still gets the render caution (QPC scales for any target).
        let native = unique_temp_dir("chrono-rt-qpc-native");
        std::fs::create_dir_all(&native).unwrap();
        let native_target = native.join("Native.exe");
        std::fs::write(&native_target, b"").unwrap();
        assert_eq!(
            detect_runtime_warnings(&native_target, true),
            vec!["qpc.scaled_render_may_distort".to_string()]
        );

        std::fs::remove_dir_all(&dir).ok();
        std::fs::remove_dir_all(&native).ok();
    }

    #[test]
    fn detect_flags_the_engine_ceiling_a_session_cannot_lift() {
        // A game is the one target where covering every clock still does not deliver the speed asked for:
        // the engine clamps the step it advances the simulation by (Time.maximumDeltaTime, Unity's own
        // scripting reference), so the gameplay tops out on its own. Saying nothing would be the silent
        // non-coverage the product rules out - the report would read Works over an application that
        // visibly ignored the rate.
        let dir = unique_temp_dir("chrono-rt-engine");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("UnityPlayer.dll"), b"").unwrap();
        let target = dir.join("Game.exe");
        std::fs::write(&target, b"").unwrap();

        // One of the two is true at a time: a game whose counter is left real does not speed up at all, and
        // one that does speed up stops at the engine's own ceiling.
        assert_eq!(detect_runtime_warnings(&target, false), ["runtime.unity_frame_time_qpc"]);
        assert_eq!(
            detect_runtime_warnings(&target, true),
            ["qpc.scaled_render_may_distort", "runtime.unity_delta_time_capped"]
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn scale_qpc_drops_the_qpc_family_and_keeps_everything_else() {
        // The failure this pairing exists for. Suppressing the "does not scale" family under --scale-qpc is
        // right, and it used to be done with an early return - which threw the whole fingerprint away. A
        // game is the target most likely to be run with --scale-qpc AND the one that needs the engine
        // ceiling warning, so that warning reached it least often of all.
        let dir = unique_temp_dir("chrono-rt-engine-qpc");
        std::fs::create_dir_all(dir.join("_internal")).unwrap();
        std::fs::write(dir.join("_internal").join("python314.dll"), b"").unwrap();
        std::fs::write(dir.join("UnityPlayer.dll"), b"").unwrap();
        let target = dir.join("Game.exe");
        std::fs::write(&target, b"").unwrap();

        let keys = detect_runtime_warnings(&target, true);

        // The QPC family goes, because under the flag it would be untrue.
        assert!(
            !keys.iter().any(|k| k == "runtime.python_monotonic_qpc"),
            "the QPC family must not survive --scale-qpc, got: {keys:?}"
        );
        // The render caution and the engine ceiling both stay - one is about the flag, the other about
        // the target, and neither answers for the other.
        assert!(keys.iter().any(|k| k == "qpc.scaled_render_may_distort"), "got: {keys:?}");
        assert!(keys.iter().any(|k| k == "runtime.unity_delta_time_capped"), "got: {keys:?}");
        std::fs::remove_dir_all(&dir).ok();
    }
}
