//! The code a program ended with: how it is written, and whether it says the program crashed.

/// Human label for the target's own exit code. `GetExitCodeProcess` yields a u32 that the wire
/// carries as an i32, so a crash arrives as a large negative number - an access violation reads as
/// -1073741819, which tells a tester nothing. A negative code therefore also gets the hexadecimal
/// form (0xC0000005 there), which is the one that can be looked up.
pub(crate) fn exit_code_label(code: i32) -> String {
    if code < 0 {
        format!("{code} (0x{:08X})", code as u32)
    } else {
        code.to_string()
    }
}

/// The code a program ends with when Windows ends it on Ctrl+C or a closed console: an error status,
/// but the program was stopped, not broken.
const STATUS_CONTROL_C_EXIT: u32 = 0xC000_013A;

/// The code a program ends with when it hit a breakpoint no debugger took - a warning status, and still
/// a crash.
const STATUS_BREAKPOINT: u32 = 0x8000_0003;

/// Whether a process that ended with `code` crashed: Windows ends a program stopped by an exception it
/// did not handle with that exception's status as its exit code. An error status of Windows itself
/// (0xC0000005 an access violation, 0xC0000409 a fail-fast, 0xC00000FD a stack overflow, 0xC0000374 a
/// corrupted heap), an error status of a runtime (0xE06D7363 a C++ exception, 0xE0434352 a .NET one) and
/// a breakpoint nobody took are all a crash. A program may end with such a number on purpose, and that
/// is read as a crash too - outside the process nothing tells the two apart.
///
/// Not a crash: Ctrl+C or a closed console, and a negative number a program returns itself (-1, -2),
/// whose reserved bit no status has.
pub(crate) fn ended_by_crash(code: i32) -> bool {
    let status = code as u32;
    let windows_error = status & 0xF000_0000 == 0xC000_0000 && status != STATUS_CONTROL_C_EXIT;
    let runtime_error = status & 0xF000_0000 == 0xE000_0000;
    windows_error || runtime_error || status == STATUS_BREAKPOINT
}
