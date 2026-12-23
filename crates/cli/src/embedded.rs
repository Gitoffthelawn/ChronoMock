//! Embedded web engines: a Chromium that lives INSIDE the application under test (WebView2 in a
//! .NET or native host, Qt WebEngine in a Qt or Python host, CEF in whatever embeds it), as opposed
//! to a Chromium that IS the application, which the `cdp` path drives.
//!
//! Measured 2026-09-21 on one host of each of the first two kinds: the native session covers the
//! host and the browser process, and the RENDERER - the process the page's `Date.now()` and timers
//! live in - is spawned through the Chromium sandbox, which bypasses the CreateProcess* detours, so
//! nothing injects into it and the page runs on the real clock while the host runs on the session
//! clock. This module is what lets the audit say so (untouchable rule 4): it reads the role of an
//! uncovered child off its command line and recognises an engine's subprocesses by image name.
//! Reaching them is a later slice, and it starts here too.

use chrono_mech::engine::BACKGROUND_TIMER_SWITCHES;

/// The `--type=` value every Chromium-based engine puts on the command line of each subprocess it
/// spawns: `renderer`, `gpu-process`, `utility`, `crashpad-handler` and so on. The one signal that
/// tells a renderer apart from the rest, and the same for WebView2, Qt WebEngine and CEF - a CEF
/// subprocess is usually the application's own executable relaunched, so its image name says
/// nothing and this is all there is.
///
/// Returns the value only when the whole of it is a word a Chromium role is made of - ASCII
/// letters, digits, `-` and `_`, at most 32 of them. Anything else is NOT a role and reads as none:
/// the command line is text from the target's world, the value goes on the wire and into the report
/// as a word, and a token that had to be cleaned up to look like `renderer` must not be taken for
/// one (a stripped-down `ren|derer` would have made the strong claim on no evidence). A token inside
/// quotes is not matched - Chromium never quotes this one.
pub(crate) fn role_from_command_line(command_line: &str) -> Option<String> {
    const MAX_ROLE_CHARS: usize = 32;
    let value = command_line.split_whitespace().find_map(|token| token.strip_prefix("--type="))?;
    let is_role_char = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    let valid = !value.is_empty() && value.len() <= MAX_ROLE_CHARS && value.chars().all(is_role_char);
    valid.then(|| value.to_string())
}

/// Whether a role read by [`role_from_command_line`] is the renderer - the process the page's
/// JavaScript runs in. An uncovered renderer means every page in it read the real clock.
pub(crate) fn is_renderer_role(role: &str) -> bool {
    role == "renderer"
}

/// Whether an uncovered child is a subprocess of an embedded Chromium web engine, by the image name
/// its runtime gives every renderer, GPU and utility process. These are the names of RUNTIMES, not
/// of any application: the WebView2 Runtime's `msedgewebview2.exe` and Qt WebEngine's
/// `QtWebEngineProcess.exe`. Case-insensitive, because the OS is.
///
/// This says "an engine is in this application", not "its renderer is uncovered" - the same name
/// belongs to the GPU and utility processes. The renderer question is answered by the role.
pub(crate) fn is_web_engine_subprocess(image: &str) -> bool {
    const ENGINE_SUBPROCESSES: &[&str] = &["msedgewebview2.exe", "qtwebengineprocess.exe"];
    let lower = image.to_ascii_lowercase();
    ENGINE_SUBPROCESSES.contains(&lower.as_str())
}


/// The variable Qt WebEngine opens its DevTools endpoint from. The port has to be explicit:
/// measured 2026-09-21, a zero opens nothing.
pub(crate) const QT_DEBUGGING_VAR: &str = "QTWEBENGINE_REMOTE_DEBUGGING";


/// The variable Qt WebEngine reads extra Chromium switches from (Qt documentation, "Qt WebEngine
/// Debugging and Profiling" and "Using Command-Line Arguments"). Written only to keep timers at speed in
/// hidden windows (R4-N28), on top of what the tester set.
pub(crate) const QT_FLAGS_VAR: &str = "QTWEBENGINE_CHROMIUM_FLAGS";

/// The variables that make a Qt WebEngine open a DevTools port, merged with what the tester's
/// environment already says - `current` is looked up by name, without regard to case, the way the
/// system looks variables up. WebView2 has a variable of its own and is not reached through it: the hook
/// writes its switches where the browser is started (`chrono_ctl::engine`, ADR-33). Qt starts no browser
/// process - its engine runs in the application itself - so for Qt the environment is the one way in.
///
/// - The tester's value stands untouched when there is one (an explicit port of their own
///   choosing), otherwise `127.0.0.1:<qt_port>`, a port the caller found free a moment ago.
/// - `keep_timers` (R4-N28): the switches that stop the engine slowing the timers of a hidden window
///   go after the tester's own, to Qt's flags variable.
///
/// Pure over `current`, so the merge is tested without an environment.
pub(crate) fn engine_env(current: &[(String, String)], qt_port: u16, keep_timers: bool) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if testers_qt_value(current).is_none() {
        out.push((QT_DEBUGGING_VAR.to_string(), format!("127.0.0.1:{qt_port}")));
    }
    if keep_timers {
        let flags = appended(variable(current, QT_FLAGS_VAR).unwrap_or(""), &BACKGROUND_TIMER_SWITCHES);
        out.push((QT_FLAGS_VAR.to_string(), flags));
    }
    out
}

/// The value of the variable `name` in `current`, looked up by name without regard to case, the way the
/// system looks variables up.
pub(crate) fn variable<'a>(current: &'a [(String, String)], name: &str) -> Option<&'a str> {
    current.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
}

/// The tester's own value of the Qt debugging variable, when there is one: an empty value is no choice.
fn testers_qt_value(current: &[(String, String)]) -> Option<&str> {
    variable(current, QT_DEBUGGING_VAR).map(str::trim).filter(|v| !v.is_empty())
}

/// The port a Qt engine of the session is told to open (R4-N29): the tester's own value of its variable
/// when there is one - a port, or an address and a port (Qt documentation, "Qt WebEngine Debugging and
/// Profiling") - and otherwise `ours`, the port [`engine_env`] puts there. `None` for a value of the
/// tester's that names no port an engine can open, and then no port is known. Pure over `current`.
pub(crate) fn qt_port_told(current: &[(String, String)], ours: u16) -> Option<u16> {
    match testers_qt_value(current) {
        Some(value) => value.rsplit(':').next().and_then(|port| port.trim().parse::<u16>().ok()).filter(|&port| port != 0),
        None => Some(ours),
    }
}

/// A switch list with `ours` after what was there, one space apart.
pub(crate) fn appended(existing: &str, ours: &[&str]) -> String {
    if existing.trim().is_empty() {
        ours.join(" ")
    } else {
        format!("{} {}", existing.trim_end(), ours.join(" "))
    }
}


/// Whether a `/json/version` reply is a Chromium DevTools endpoint's: it names the WebSocket URL
/// of its browser target. A listener where an engine can be gets asked (`cdp_discover`), and an
/// application's own HTTP server there answering with something else is not an engine.
pub(crate) fn is_devtools_version(reply: &serde_json::Value) -> bool {
    reply.get("webSocketDebuggerUrl").and_then(serde_json::Value::as_str).is_some_and(|u| !u.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(n: &str, v: &str) -> (String, String) {
        (n.to_string(), v.to_string())
    }

    /// A clean environment gets the Qt variable and nothing for WebView2: a variable there made WebView2
    /// refuse the page when a copy of the application was already running outside the session (ADR-33).
    #[test]
    fn a_clean_environment_gets_the_qt_variable_alone() {
        assert_eq!(engine_env(&[], 9333, false), vec![pair(QT_DEBUGGING_VAR, "127.0.0.1:9333")]);
    }

    #[test]
    fn a_tester_who_chose_a_debugging_endpoint_keeps_it() {
        let qt = engine_env(&[pair("QtWebEngine_Remote_Debugging", "127.0.0.1:5555")], 1, false);
        assert!(qt.iter().all(|(n, _)| n != QT_DEBUGGING_VAR));
        // An empty Qt value is no choice at all.
        let empty = engine_env(&[pair(QT_DEBUGGING_VAR, "  ")], 7, false);
        assert!(empty.contains(&pair(QT_DEBUGGING_VAR, "127.0.0.1:7")));
    }

    /// The Qt engine opens the port its variable names: the session's when the tester set none, the
    /// tester's own otherwise - a port alone or after an address - and no known port for a value that
    /// names none an engine can open.
    #[test]
    fn the_qt_port_told_is_the_testers_own_or_ours() {
        assert_eq!(qt_port_told(&[], 45_001), Some(45_001));
        assert_eq!(qt_port_told(&[pair(QT_DEBUGGING_VAR, "  ")], 45_001), Some(45_001), "an empty value is no choice");
        assert_eq!(qt_port_told(&[pair("qtwebengine_remote_debugging", "9222")], 45_001), Some(9222));
        assert_eq!(qt_port_told(&[pair(QT_DEBUGGING_VAR, "127.0.0.1:9333")], 45_001), Some(9333));
        assert_eq!(qt_port_told(&[pair(QT_DEBUGGING_VAR, " 0.0.0.0:9444 ")], 45_001), Some(9444));
        assert_eq!(qt_port_told(&[pair(QT_DEBUGGING_VAR, "[::1]:9555")], 45_001), Some(9555));
        for none in ["0", "127.0.0.1:0", "localhost", "127.0.0.1:70000", "9222:"] {
            assert_eq!(qt_port_told(&[pair(QT_DEBUGGING_VAR, none)], 45_001), None, "{none}");
        }
    }

    /// Asked to keep timers at speed in hidden windows, the session gives Qt the switches in its flags
    /// variable, after whatever the tester set (R4-N28).
    #[test]
    fn the_timer_switches_reach_qt_after_the_tester_s_own() {
        let switches = BACKGROUND_TIMER_SWITCHES.join(" ");
        assert_eq!(
            engine_env(&[], 9333, true),
            vec![pair(QT_DEBUGGING_VAR, "127.0.0.1:9333"), pair(QT_FLAGS_VAR, &switches)]
        );
        let own = engine_env(&[pair("qtwebengine_chromium_flags", "--mine ")], 1, true);
        assert!(own.contains(&pair(QT_FLAGS_VAR, &format!("--mine {switches}"))));
        assert!(engine_env(&[], 1, false).iter().all(|(n, _)| n != QT_FLAGS_VAR), "not asked, not written");
    }

    #[test]
    fn a_devtools_version_reply_names_its_browser_endpoint_and_anything_else_does_not() {
        assert!(is_devtools_version(&serde_json::json!({ "Browser": "Edg/153", "webSocketDebuggerUrl": "ws://127.0.0.1:1/devtools/browser/x" })));
        assert!(!is_devtools_version(&serde_json::json!({ "webSocketDebuggerUrl": "" })));
        assert!(!is_devtools_version(&serde_json::json!({ "status": "ok" })));
        assert!(!is_devtools_version(&serde_json::json!("text")));
    }

    #[test]
    fn recognises_both_engines_case_insensitively() {
        assert!(is_web_engine_subprocess("msedgewebview2.exe"));
        assert!(is_web_engine_subprocess("MSEDGEWEBVIEW2.EXE"));
        assert!(is_web_engine_subprocess("QtWebEngineProcess.exe"));
    }

    #[test]
    fn an_ordinary_child_is_not_an_engine() {
        assert!(!is_web_engine_subprocess("helper.exe"));
        assert!(!is_web_engine_subprocess("conhost.exe"));
        assert!(!is_web_engine_subprocess(""));
    }

    /// The role sits anywhere on a real Chromium command line, among quoted paths and other flags.
    #[test]
    fn reads_the_role_off_a_chromium_command_line() {
        let line = r#""C:\Program Files\Engine\engine.exe" --type=renderer --field-trial-handle=1 --lang=en"#;
        assert_eq!(role_from_command_line(line).as_deref(), Some("renderer"));
        let gpu = r#""C:\x\app.exe" --disable-gpu-sandbox --type=gpu-process --gpu-preferences=abc"#;
        assert_eq!(role_from_command_line(gpu).as_deref(), Some("gpu-process"));
        assert!(is_renderer_role("renderer"));
        assert!(!is_renderer_role("gpu-process"));
    }

    /// No `--type=` means no role - a plain child says nothing about web engines. A quoted token,
    /// a `--type` without a value and an empty value all read as none rather than as something.
    #[test]
    fn a_command_line_without_a_role_reads_as_none() {
        assert_eq!(role_from_command_line(r#"C:\tools\p1.exe 500 3"#), None);
        assert_eq!(role_from_command_line(r#"app.exe "--type=renderer""#), None);
        assert_eq!(role_from_command_line("app.exe --type renderer"), None);
        assert_eq!(role_from_command_line("app.exe --type="), None);
        assert_eq!(role_from_command_line(""), None);
    }

    /// The value is the target's text: a token that is not wholly a word is not a role, so nothing
    /// the target writes there can reach the report as anything but a word - and nothing it writes
    /// can be cleaned up INTO the one word that makes the strong claim.
    #[test]
    fn a_role_is_a_whole_word_or_nothing() {
        let long = format!("app.exe --type={}", "x".repeat(100));
        assert_eq!(role_from_command_line(&long), None, "too long is not a role");
        assert_eq!(role_from_command_line("app.exe --type=ren|derer\"rm"), None, "never stripped into one");
        // A Unicode line separator is white space to the tokenizer: it ends the token, it is never
        // part of one, so the value before it is the whole role and the value after it is another token.
        assert_eq!(role_from_command_line("app.exe --type=renderer\u{2028}x").as_deref(), Some("renderer"));
        assert_eq!(role_from_command_line("app.exe --type=\u{2028}"), None);
        assert_eq!(role_from_command_line("app.exe --type=crashpad-handler").as_deref(), Some("crashpad-handler"));
        assert_eq!(role_from_command_line("app.exe --type=ppapi_broker").as_deref(), Some("ppapi_broker"));
    }
}
