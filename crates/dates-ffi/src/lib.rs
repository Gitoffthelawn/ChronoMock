// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
// MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The date library behind a C interface: one JSON request in, one JSON document out.
//!
//! The npm package loads this crate built for WebAssembly, and the PyPI package loads it built as a native
//! library on Windows, Linux and macOS. Each package ships the build of its own release, so this interface
//! is the glue between two halves of one package and not a contract of its own. The contract is the JSON
//! of [`chronomock::call_json`], and this crate answers every request exactly as that function does.
//!
//! Four functions, and who owns what:
//!
//! * [`chronomock_call`] reads `len` bytes of UTF-8 JSON at `request` and returns the answer, a JSON
//!   document ended by a zero byte. JSON never holds a raw zero byte (serde writes a control character as
//!   an escape), so the first zero is the end. The caller reads the answer, writes nothing into it, and
//!   hands it to [`chronomock_free`], once.
//! * [`chronomock_free`] takes the answer back. It needs no length, so a binding cannot hand it a wrong
//!   one - a length counted in UTF-16 units instead of bytes is an easy mistake in JavaScript.
//! * [`chronomock_alloc`] and [`chronomock_dealloc`] give and take back room for a request. Only
//!   WebAssembly needs them: JavaScript can write the request nowhere else the library can read. A native
//!   caller passes a pointer to its own bytes.
//!
//! The request is a pointer and a length rather than a text ended by a zero byte, because a zero byte in
//! the middle would cut the request short and the library would answer another question than
//! [`chronomock::call_json`] does.
//!
//! A null answer means there is no document, and a binding raises an error that names a bug: the bytes
//! were not UTF-8, the request pointer was null with a length above zero, or the library failed. A native
//! build catches a panic of the library and answers null. In WebAssembly a panic stops the instance (it
//! traps), and the binding starts a new one.

#![deny(unsafe_op_in_unsafe_fn)]
#![deny(clippy::undocumented_unsafe_blocks)]

use std::alloc::{alloc_zeroed, dealloc, Layout};
use std::ffi::{c_char, CString};
use std::panic::catch_unwind;
use std::ptr::{null_mut, NonNull};

/// Answer one request: [`chronomock::call_json`] on its bytes, as a C string.
///
/// Returns null when there is no document: the bytes are not UTF-8, `request` is null while `len` is
/// above zero, or the library failed. A null `request` with `len` zero is the empty request, which the
/// library refuses with `request.invalid` like any text that is not JSON.
///
/// # Safety
///
/// `request` is null or points at `len` bytes the caller may read, which nothing changes until this
/// returns. A non-null answer is read and not written: its one zero byte is its end, and
/// [`chronomock_free`] finds its length by it. It is freed with [`chronomock_free`], once, and with nothing
/// else.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn chronomock_call(request: *const u8, len: usize) -> *mut c_char {
    let bytes: &[u8] = if len == 0 {
        &[]
    } else if request.is_null() {
        return null_mut();
    } else {
        // SAFETY: the caller hands over `len` readable bytes at `request`, which is not null, and keeps
        // them unchanged for the call. A `u8` needs no alignment.
        unsafe { std::slice::from_raw_parts(request, len) }
    };
    answer(bytes, chronomock::call_json).map_or(null_mut(), CString::into_raw)
}

/// The answer to `bytes` from `call`, as a C string, or none: bytes that are not UTF-8, a panic of `call`,
/// or an answer with a zero byte in it, which no C string can carry whole.
///
/// `call` is [`chronomock::call_json`] in the library. The tests hand in a function that panics or writes
/// a zero byte, which the library never does.
fn answer(bytes: &[u8], call: fn(&str) -> String) -> Option<CString> {
    let request = std::str::from_utf8(bytes).ok()?;
    let document = catch_unwind(|| call(request)).ok()?;
    CString::new(document).ok()
}

/// Take back an answer of [`chronomock_call`]. A null answer is nothing to free.
///
/// # Safety
///
/// `answer` is null or a pointer [`chronomock_call`] returned that nothing has freed yet, with nothing
/// written into it since. The length of the memory given back is found again by the answer's zero byte,
/// so a zero written earlier in it, or its last one overwritten, would give back memory of another size.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn chronomock_free(answer: *mut c_char) {
    if !answer.is_null() {
        // SAFETY: a non-null answer came from `CString::into_raw` in `chronomock_call`, and the caller
        // frees it once. Its length is found again by its zero byte, the only one in it, because the
        // caller writes nothing into it.
        drop(unsafe { CString::from_raw(answer) });
    }
}

/// Room for a request of `len` bytes, set to zero, which the caller writes and hands to
/// [`chronomock_call`], then gives back with [`chronomock_dealloc`] and the same `len`.
///
/// Returns null when the memory cannot be had, rather than ending the process. For `len` zero it returns
/// a pointer that is not null and owns nothing.
#[unsafe(no_mangle)]
pub extern "C" fn chronomock_alloc(len: usize) -> *mut u8 {
    match Layout::array::<u8>(len) {
        Ok(layout) if layout.size() > 0 => {
            // SAFETY: the layout's size is above zero, which is all `alloc_zeroed` asks. It answers null
            // when the allocator has no room.
            unsafe { alloc_zeroed(layout) }
        }
        Ok(_) => NonNull::<u8>::dangling().as_ptr(),
        // More than `isize::MAX` bytes, which no allocation can be.
        Err(_) => null_mut(),
    }
}

/// Give back room from [`chronomock_alloc`]. A null pointer or a `len` of zero is nothing to give back.
///
/// # Safety
///
/// `ptr` is null or a pointer [`chronomock_alloc`] returned for this same `len`, not given back yet.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn chronomock_dealloc(ptr: *mut u8, len: usize) {
    if ptr.is_null() || len == 0 {
        return;
    }
    // A length no allocation can have was never handed out, so there is nothing to give back.
    if let Ok(layout) = Layout::array::<u8>(len) {
        // SAFETY: `ptr` came from `alloc_zeroed` with this layout (same `len`, the alignment of `u8`) in
        // `chronomock_alloc`, and the caller gives it back once.
        unsafe { dealloc(ptr, layout) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chronomock::call_json;
    use chronomock::request::MAX_REQUEST_BYTES;
    use proptest::prelude::*;
    use std::ffi::CStr;

    /// The answer to `bytes` through the C interface, read and freed the way a binding does it.
    fn through_c(bytes: &[u8]) -> Option<String> {
        // SAFETY: a slice's own pointer and length.
        let answer = unsafe { chronomock_call(bytes.as_ptr(), bytes.len()) };
        if answer.is_null() {
            return None;
        }
        // SAFETY: a non-null answer is a C string `chronomock_call` wrote, freed below and not before.
        let text = unsafe { CStr::from_ptr(answer) }.to_str().expect("an answer is UTF-8").to_string();
        // SAFETY: the answer of the call above, freed once.
        unsafe { chronomock_free(answer) };
        Some(text)
    }

    const NOW: &str = r#""now": "2026-12-01T09:30:00Z", "zone": "+01:00""#;

    /// Each question and each kind of refusal comes back as the very bytes `call_json` writes.
    #[test]
    fn every_request_gets_the_document_call_json_writes() {
        let requests = [
            r#"{"op": "calendars"}"#.to_string(),
            r#"{"op": "presets"}"#.to_string(),
            format!(r#"{{"op": "calc", {NOW}, "base": "2026-01-31T00:00:00", "steps": [{{"shift": "+1mo"}}]}}"#),
            format!(r#"{{"op": "calc", {NOW}, "preset": "trial-last-day", "params": {{"start_date": "2026-02-10"}}}}"#),
            format!(r#"{{"op": "analyze", {NOW}, "date": "2026-01-06", "calendar": "pl"}}"#),
            format!(r#"{{"op": "calc", {NOW}, "steps": [{{"shift": "+3bd"}}]}}"#),
            format!(r#"{{"op": "calc", {NOW}, "calendar": "żółw"}}"#),
            r#"{"op": "fly"}"#.to_string(),
            "not json".to_string(),
            String::new(),
            format!(r#"{{"op": "presets", "pad": "{}"}}"#, "x".repeat(MAX_REQUEST_BYTES)),
        ];
        for request in &requests {
            let said = through_c(request.as_bytes());
            assert_eq!(said.as_deref(), Some(call_json(request).as_str()), "{}", &request[..request.len().min(80)]);
        }
        // A word the request wrote outside ASCII comes back as it was written, not as escapes.
        let refusal = through_c(requests[6].as_bytes()).expect("an answer");
        assert!(refusal.contains("żółw"), "{refusal}");
    }

    /// A zero byte a request writes (`\u0000`) comes back escaped, so the answer is still one C string,
    /// whichever field carried it.
    #[test]
    fn a_zero_byte_a_request_writes_comes_back_escaped() {
        let fields = [
            r#""format": "dd\u0000MM""#,
            r#""calendar": "p\u0000l""#,
            r#""base": "2026-01-31T00:00:00\u0000""#,
            r#""steps": [{"shift": "+1\u0000d"}]"#,
            r#""preset": "trial\u0000""#,
            r#""preset": "trial-last-day", "params": {"start_date": "2026-02-10\u0000"}"#,
        ];
        let mut echoed = 0;
        for field in fields {
            let request = format!(r#"{{"op": "calc", {NOW}, {field}}}"#);
            let said = through_c(request.as_bytes()).unwrap_or_else(|| panic!("no answer to {field}"));
            assert_eq!(said, call_json(&request), "{field}");
            serde_json::from_str::<serde_json::Value>(&said).unwrap_or_else(|e| panic!("{field}: not JSON ({e}): {said}"));
            echoed += usize::from(said.contains(r"\u0000"));
        }
        let analysis = format!(r#"{{"op": "analyze", {NOW}, "date": "2026-01-06\u0000"}}"#);
        assert_eq!(through_c(analysis.as_bytes()), Some(call_json(&analysis)));
        // The format mask writes the zero into the answer itself: without that, this test would prove
        // nothing about a zero on its way back.
        assert!(echoed >= 1, "no answer carried the zero back, so the escape was never tested");
    }

    /// Bytes that are not UTF-8 get no answer: the library reads text, and guessing at the bytes would
    /// answer another question.
    #[test]
    fn bytes_that_are_not_utf8_get_no_answer() {
        for bytes in [&b"\xff"[..], b"{\"op\": \"calendars\xff\"}", b"{\"op\": \"\xed\xa0\x80\"}"] {
            assert_eq!(through_c(bytes), None, "{bytes:?}");
        }
    }

    /// The length says where the request ends, not a zero byte inside it.
    #[test]
    fn a_zero_byte_inside_the_request_does_not_end_it() {
        let request = "{\"op\": \"calendars\"}\0 and more";
        let said = through_c(request.as_bytes()).expect("an answer");
        assert_eq!(said, call_json(request));
        assert!(said.contains(r#""key":"request.invalid""#), "{said}");
    }

    /// A null request with no length is the empty request, and with a length it is a caller's bug.
    #[test]
    fn a_null_request_is_empty_only_when_it_has_no_length() {
        // SAFETY: a null pointer with length zero is read as no bytes.
        let empty = unsafe { chronomock_call(std::ptr::null(), 0) };
        assert!(!empty.is_null());
        // SAFETY: the answer above, read before it is freed.
        let said = unsafe { CStr::from_ptr(empty) }.to_str().expect("UTF-8").to_string();
        // SAFETY: the answer above, freed once.
        unsafe { chronomock_free(empty) };
        assert_eq!(said, call_json(""));
        // SAFETY: a null pointer is refused before anything is read.
        assert!(unsafe { chronomock_call(std::ptr::null(), 5) }.is_null());
        // SAFETY: a null answer is nothing to free.
        unsafe { chronomock_free(null_mut()) };
    }

    /// A panic of the library and an answer with a zero byte in it are no answer, never a broken one.
    #[test]
    fn a_failing_library_gives_no_answer() {
        fn panics(_: &str) -> String {
            panic!("a defect of the library")
        }
        fn writes_a_zero(_: &str) -> String {
            "{\"schema\":\"x\0\"}".to_string()
        }
        assert!(answer(b"{}", panics).is_none(), "a panic came back as an answer");
        assert!(answer(b"{}", writes_a_zero).is_none(), "an answer with a zero byte came back cut short");
        assert!(answer(b"{}", call_json).is_some(), "the library itself gave no answer");
    }

    /// Room for a request is set to zero, carries a request, and goes back. Zero bytes is a pointer that
    /// owns nothing, and a length no allocation can have is null.
    #[test]
    fn room_for_a_request_is_given_and_taken_back() {
        let request = br#"{"op": "calendars"}"#;
        let room = chronomock_alloc(request.len());
        assert!(!room.is_null());
        // SAFETY: `room` holds `request.len()` bytes, written once here and read by the call below.
        let written = unsafe {
            assert!(std::slice::from_raw_parts(room, request.len()).iter().all(|b| *b == 0), "the room was not zeroed");
            std::ptr::copy_nonoverlapping(request.as_ptr(), room, request.len());
            std::slice::from_raw_parts(room, request.len())
        };
        assert_eq!(through_c(written).as_deref(), Some(call_json(r#"{"op": "calendars"}"#).as_str()));
        // SAFETY: the room above with its own length, given back once.
        unsafe { chronomock_dealloc(room, request.len()) };

        let nothing = chronomock_alloc(0);
        assert!(!nothing.is_null(), "zero bytes came back as null, which means no memory");
        // SAFETY: zero bytes and null are nothing to give back.
        unsafe {
            chronomock_dealloc(nothing, 0);
            chronomock_dealloc(null_mut(), 8);
        }
        assert!(chronomock_alloc(usize::MAX).is_null(), "a length no allocation can have was not refused");
    }

    proptest! {
        /// Whatever the bytes, the C interface answers as `call_json` does, or not at all when they are
        /// not UTF-8.
        #[test]
        fn any_bytes_get_the_answer_of_call_json(bytes in proptest::collection::vec(any::<u8>(), 0..256)) {
            let expected = std::str::from_utf8(&bytes).ok().map(call_json);
            prop_assert_eq!(through_c(&bytes), expected);
        }

        /// Whatever the text, the answer is the one `call_json` writes.
        #[test]
        fn any_text_gets_the_answer_of_call_json(text in "\\PC{0,200}") {
            prop_assert_eq!(through_c(text.as_bytes()), Some(call_json(&text)));
        }
    }
}
