//! The connection observer: a connection the application makes is counted, never touched.

use std::ffi::c_void;

use chrono_ctl::IDX_CONNECT;
use windows::Win32::Foundation::HANDLE;

use crate::block::bump;
use crate::originals::{O_NTDIOCF, STATUS_UNSUCCESSFUL};

/// The socket driver's control code for a connection made by `connect` or `WSAConnect`.
///
/// Not documented by Microsoft. Measured on both bitnesses (2026-09-23) as the one code a connection
/// attempt through either API sends, once, and corroborated by reverse engineering of the driver,
/// which names its handler AfdConnect. The driver builds its codes as (0x12 << 12) | (op << 2) | method,
/// NOT with the usual CTL_CODE layout, which is why the value looks like device type 1.
const AFD_CONNECT: u32 = 0x12007;

/// The socket driver's control code for a connection made by `ConnectEx`, which `WSAConnectByName`,
/// `WSAConnectByList`, WinHTTP and WinINet all use. The driver names its handler AfdSuperConnect.
/// Measured and corroborated the same way as `AFD_CONNECT`.
const AFD_SUPER_CONNECT: u32 = 0x120C7;

/// Whether a device control code is a network connection attempt. Every path measured sends exactly
/// one of the two codes per attempt, never both, and a datagram sent without a connection sends
/// neither - it is not a connection.
fn is_connection_attempt(code: u32) -> bool {
    code == AFD_CONNECT || code == AFD_SUPER_CONNECT
}

// The connection observer (SourceObserved, channel `connect`): a network connection is a suspected
// SERVER time source, which no local hook can cover. Every Winsock connection attempt reaches the
// socket driver through this one function, whichever API the application called - which is why it is
// detoured here and not on ws2_32's `connect`, which two of the three ways to connect never call
// (`ChannelDef::export`). We read the control code, COUNT a connection, and forward every argument
// untouched. Like timeSetEvent: no guard, no detached check, since we never change the call.
//
// This runs for every device control call in the process, socket reads and writes included, so it is
// two comparisons and a forward: measured against 200 000 socket polls, the difference stayed inside
// the run-to-run noise on both bitnesses. The unreachable None path returns STATUS_UNSUCCESSFUL so an
// un-hooked call never fakes success.
#[allow(clippy::too_many_arguments)]
pub(crate) unsafe extern "system" fn h_ntdiocf(
    file: HANDLE,
    event: HANDLE,
    apc: *const c_void,
    apc_context: *const c_void,
    io_status: *mut c_void,
    code: u32,
    input: *const c_void,
    input_len: u32,
    output: *mut c_void,
    output_len: u32,
) -> i32 { unsafe {
    let o = match O_NTDIOCF.get() {
        Some(o) => o,
        None => return STATUS_UNSUCCESSFUL,
    };
    if is_connection_attempt(code) {
        bump(IDX_CONNECT);
    }
    o(file, event, apc, apc_context, io_status, code, input, input_len, output, output_len)
}}

#[cfg(test)]
mod tests {
    use super::*;

    /// The codes the connection observer counts, and the neighbours it must not, all measured on this
    /// machine's socket driver (2026-09-23). The last one is a network code in the ordinary CTL_CODE
    /// layout that name resolution sends - the value a filter built on that layout would have matched.
    #[test]
    fn only_the_two_connection_codes_count_as_a_connection_attempt() {
        assert!(is_connection_attempt(0x12007), "connect and WSAConnect");
        assert!(is_connection_attempt(0x120C7), "ConnectEx and everything built on it");
        for other in [0x12003, 0x12023, 0x12024, 0x12047, 0x120BF, 0x120007] {
            assert!(!is_connection_attempt(other), "0x{other:x} is not a connection attempt");
        }
    }
}
