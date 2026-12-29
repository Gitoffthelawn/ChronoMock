//! Why a session could not be prepared, and what a Win32 failure says: the operation, the number, and the
//! reason in words for the common ones.

/// Why preparing a session failed. Each variant carries a message from the point of
/// origin (zasady/06 section 9) - the caller maps it to a protocol error key.
#[derive(Debug)]
pub enum PrepareError {
    /// The moment or its zone cannot be a session clock (`chrono_core::session_instant`).
    Moment(chrono_core::SessionMomentError),
    Control(String),
    Launch(String),
    Inject(String),
    /// The target ended while Windows was loading it, before its entry point, with this exit
    /// code - the loader's status when a static import was missing, of the other bitness, lacked a
    /// function or would not initialise (R4-S6). Nothing about the hook is known: it never got its turn.
    EndedLoading(u32),
    /// Another session's core (this pid) is already running - single-session limit (fixed section
    /// name). The caller refuses rather than sharing one control block between two sessions.
    SessionActive(u32),
    /// The running program a session was to be put on cannot be, or not by this core (ADR-40). Nothing was
    /// done to it.
    Attach(AttachRefusal),
    /// The target runs at a different bitness than this core, so `CreateRemoteThread` +
    /// `LoadLibraryW` cannot reach it - a known impossibility, declared before the attempt rather
    /// than after (R2-S1). Carries the two machine labels, target first.
    BitnessMismatch(&'static str, &'static str),
}

/// Why a running program cannot be put on the session's clock. Nothing was done to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachRefusal {
    /// It has ended.
    Gone,
    /// It has ended, and its number belongs to another program now.
    Replaced,
    /// This account may not reach it: it runs as administrator or under another account, and the core does
    /// not run as administrator.
    NotAllowed,
    /// Windows protects it from every other program, as it does with antivirus programs and its own core.
    Protected,
    /// It is Chrono Mock.
    Ours,
    /// It is a part of Windows that everything else depends on.
    PartOfWindows,
    /// Windows keeps it in a container of its own, where it cannot see the session.
    Packaged,
    /// An earlier session was in it, and what that one left cannot be used again.
    InAnEarlierSession,
}

/// A Win32 failure as a sentence a person can act on: what was being done, why it failed when we can
/// say, and the raw code for a bug report.
///
/// Written because the alternative was on screen. These failures used to be formatted with `{e:?}`,
/// which is Rust's DEBUG rendering of `windows::core::Error` - so `chrono run` on a path that does not
/// exist answered with
///
/// ```text
/// chrono core: CreateProcessW: Error { code: HRESULT(0x80070003), message: "..." }
/// ```
///
/// a struct dump rather than a sentence. Worse for a tool whose CLI is English without exception
/// (rule 15): the `message` field is filled in by Windows IN THE SYSTEM'S LANGUAGE, so on this
/// machine an English-only command line printed a Polish sentence. Measured, not supposed.
///
/// So the OS text is dropped and the code is kept. The handful of codes a tester actually meets get a
/// clause of our own - the rest are named by their number, which is what a bug report needs anyway.
pub(crate) fn win32_detail(operation: &str, e: &windows::core::Error) -> String {
    format!("{operation} failed{}", win32_reason(e))
}

/// The tail of `win32_detail` alone - the clause of ours when there is one, and always the code - for a
/// sentence that names what failed in its own words.
pub(crate) fn win32_reason(e: &windows::core::Error) -> String {
    let code = e.code().0 as u32;
    let because = match code {
        0x8007_0002 => " - the file does not exist",
        0x8007_0003 => " - the path does not exist",
        0x8007_0005 => " - access was denied",
        0x8007_0020 => " - the file is in use by another process",
        // ERROR_BAD_EXE_FORMAT. Worth naming: it is what a corrupt executable and a 16-bit or
        // non-native binary both come back as, and neither reads as "bad format" to a tester.
        0x8007_00C1 => " - the file is not a runnable executable for this machine",
        // The refusals a tester meets most and could not read from a bare number (R5-D3). Meanings from
        // MS Learn "System Error Codes": ERROR_ELEVATION_REQUIRED, ERROR_FILENAME_EXCED_RANGE,
        // ERROR_EXE_MACHINE_TYPE_MISMATCH, ERROR_VIRUS_INFECTED, ERROR_VIRUS_DELETED and
        // ERROR_ACCESS_DISABLED_BY_POLICY. An installer with a requireAdministrator manifest is the
        // ordinary way to the first.
        0x8007_02E4 => " - the program asks to run as administrator, so start Chrono Mock as administrator to test it",
        0x8007_00CE => " - the path or command line is too long",
        0x8007_00D8 => " - the program is built for a different kind of processor or Windows",
        0x8007_00E1 => " - antivirus blocked the file as a virus or unwanted software",
        0x8007_00E2 => " - antivirus removed the file as a virus or unwanted software",
        0x8007_04EC => " - a system policy blocks this program",
        _ => "",
    };
    format!("{because} (0x{code:08X})")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Win32 failure has to read as a sentence, not as a struct dump, and it has to stay ENGLISH.
    ///
    /// Both halves were broken by the same `{e:?}`: it printed `Error { code: HRESULT(0x80070003),
    /// message: "..." }`, and the message field is filled in by Windows in the SYSTEM's language - so
    /// an English-only CLI (rule 15) printed a Polish sentence on this machine.
    #[test]
    fn a_win32_failure_reads_as_a_sentence_and_keeps_its_code() {
        let missing_path = windows::core::Error::from_hresult(windows::core::HRESULT(0x8007_0003u32 as i32));
        let detail = win32_detail("CreateProcessW", &missing_path);

        assert_eq!(detail, "CreateProcessW failed - the path does not exist (0x80070003)");
        // No struct dump and no OS sentence: the two things that made this unreadable.
        assert!(!detail.contains("HRESULT("), "the Debug rendering is what this replaced: {detail}");
        assert!(!detail.contains("message:"), "the OS message is language-dependent: {detail}");
    }

    /// The refusals a tester meets most say what to do or what happened, beside the number (R5-D3): a
    /// program that wants administrator rights used to read "CreateProcessW failed (0x800702E4)".
    #[test]
    fn the_common_refusals_are_named() {
        let named = |code: u32| win32_detail("CreateProcessW", &windows::core::Error::from_hresult(windows::core::HRESULT(code as i32)));
        assert_eq!(
            named(0x8007_02E4),
            "CreateProcessW failed - the program asks to run as administrator, so start Chrono Mock as administrator to test it (0x800702E4)"
        );
        for (code, clause) in [
            (0x8007_00CEu32, "too long"),
            (0x8007_00D8, "different kind of processor"),
            (0x8007_00E1, "antivirus blocked"),
            (0x8007_00E2, "antivirus removed"),
            (0x8007_04EC, "system policy"),
        ] {
            let detail = named(code);
            assert!(detail.contains(clause) && detail.ends_with(&format!("(0x{code:08X})")), "{detail}");
        }
    }

    /// A code with no clause of ours still names the operation and the number - which is what a bug
    /// report needs. Silence about the code would be worse than the struct dump this replaced.
    #[test]
    fn an_unnamed_win32_code_still_carries_the_operation_and_the_number() {
        let odd = windows::core::Error::from_hresult(windows::core::HRESULT(0x8007_1234u32 as i32));

        assert_eq!(win32_detail("CreateRemoteThread", &odd), "CreateRemoteThread failed (0x80071234)");
    }
}
