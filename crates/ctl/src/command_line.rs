//! Another process's command line, read the way the kernel hands it over.
//!
//! The mechanism reads one to tell what an uncovered child is, and the hook reads one to tell with which
//! switches a WebView2 browser is already running (ADR-33). The call itself is each side's own, because this
//! crate has no Windows types. What the answer looks like and what may be believed of it is written once.

use core::ffi::c_void;
use core::mem::size_of;

/// `ProcessCommandLineInformation`: the information class of `NtQueryInformationProcess` that answers with
/// the process's command line as a `UNICODE_STRING` whose buffer follows it in the same block. Not on the
/// documented list for that function - it is the phnt / ReactOS number, an assessment rather than a
/// source, chosen over the documented road because that road reads the PEB of another process and a
/// 32-bit process cannot read a 64-bit PEB. The failure mode of a wrong number is a status the kernel
/// returns, never a fault: an unknown class is `STATUS_INVALID_INFO_CLASS`, a short buffer
/// `STATUS_INFO_LENGTH_MISMATCH`, and both read here as "no command line".
pub const PROCESS_COMMAND_LINE_INFORMATION: u32 = 60;

/// The longest command line Windows accepts, in UTF-16 units with its terminator (Microsoft Learn,
/// `CreateProcessW`).
pub const COMMAND_LINE_MAX: usize = 32_767;

/// `UNICODE_STRING`: how long the text is in bytes, how long it may grow, and where it is.
#[repr(C)]
struct UnicodeString {
    length: u16,
    maximum: u16,
    buffer: *const u16,
}

const HEADER: usize = size_of::<UnicodeString>();
/// The block the kernel fills: the header and the longest command line after it.
const BLOCK_BYTES: usize = HEADER + (COMMAND_LINE_MAX + 1) * size_of::<u16>();

/// The command line `query` answers with, or `None` when it answers with an error status or with something
/// that is not a string inside the block it was given.
///
/// `query` is handed a block and its size in bytes, and returns the `NTSTATUS` of
/// `NtQueryInformationProcess` asked for [`PROCESS_COMMAND_LINE_INFORMATION`].
#[must_use]
pub fn read_command_line(query: impl FnOnce(*mut c_void, u32) -> i32) -> Option<Vec<u16>> {
    // Words of eight bytes, so the header at the front is aligned.
    let mut block: Vec<u64> = vec![0; BLOCK_BYTES.div_ceil(size_of::<u64>())];
    let size = block.len() * size_of::<u64>();
    if query(block.as_mut_ptr().cast(), u32::try_from(size).ok()?) < 0 {
        return None;
    }
    let base = block.as_ptr().cast::<u8>();
    // SAFETY: the block is longer than the header and aligned for it, and any bytes are a valid header.
    let header = unsafe { base.cast::<UnicodeString>().read() };
    // The text has to lie inside the block the kernel filled, after the header - anything else is not a
    // command line we read, whatever the header claims.
    let at = (header.buffer as usize).checked_sub(base as usize)?;
    let bytes = usize::from(header.length);
    if at < HEADER || at.checked_add(bytes)? > size {
        return None;
    }
    // SAFETY: the bytes `at..at + bytes` were just checked to lie inside the block, which lives until the
    // end of this function, and each unit is read without asking for alignment.
    Some((0..bytes / size_of::<u16>()).map(|unit| unsafe { base.add(at).cast::<u16>().add(unit).read_unaligned() }).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A kernel that answers with `text` at `at` bytes into the block, and a header claiming `claimed` bytes.
    fn answer(text: &str, at: usize, claimed: u16) -> Option<Vec<u16>> {
        read_command_line(|block, size| {
            let units: Vec<u16> = text.encode_utf16().collect();
            // SAFETY: the block is `size` bytes long, and what does not fit in it is not written.
            unsafe {
                let start = block.cast::<u8>().wrapping_add(at);
                block.cast::<UnicodeString>().write(UnicodeString { length: claimed, maximum: claimed, buffer: start.cast() });
                if at + units.len() * 2 <= size as usize {
                    core::ptr::copy_nonoverlapping(units.as_ptr().cast::<u8>(), start, units.len() * 2);
                }
            }
            0
        })
    }

    #[test]
    fn a_command_line_is_the_text_the_header_points_at_inside_the_block() {
        let text = "app.exe --x";
        assert_eq!(answer(text, HEADER, 22), Some(text.encode_utf16().collect()));
        assert_eq!(answer(text, HEADER + 1, 22), Some(text.encode_utf16().collect()), "wherever in the block it starts");
        assert_eq!(answer("", HEADER, 0), Some(Vec::new()), "an empty line is a line");
        assert_eq!(answer("", 0, 8), None, "the header itself is not text");
        assert_eq!(answer("", BLOCK_BYTES, 400), None, "past the end of the block");
        assert_eq!(answer("", usize::MAX - 4, 8), None, "nowhere near the block");
        assert_eq!(read_command_line(|_, _| -1), None, "the kernel said no");
        assert_eq!(read_command_line(|_, _| 0), None, "a block left as it was points nowhere");
    }
}
