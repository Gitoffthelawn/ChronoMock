//! What the random properties of this crate share: the arguments a tester may type for a target, a
//! command line taken apart by Windows itself, and the canary of the weekly long run.
//!
//! Compiled for tests only (`#[cfg(test)] mod search;` in lib.rs). The properties stand beside the
//! code they search, each in a `mod properties`, so `cargo test properties` selects every one of
//! them - the weekly run in .github/workflows/search.yml relies on that name. chrono-core, chrono-proto
//! and chrono-cli have a file of the same name and the same kind: a crate cannot reach another crate's
//! test code.

use proptest::prelude::*;
use proptest::sample::select;
use proptest::test_runner::TestRunner;
use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::UI::Shell::CommandLineToArgvW;
use windows::core::PCWSTR;

/// An argument as a tester may type one: pieces the quoting has to carry - blanks, quotes, runs of
/// backslashes, the characters the command interpreter acts on - next to letters and wider text. No
/// zero character, which ends a command line, and no line break, which a batch script refuses.
///
/// The letters spell no program's name, because a batch script's quoting that failed would run one.
pub(crate) fn argument() -> impl Strategy<Value = String> {
    let pieces = select(vec![
        "zq", "7", " ", "\t", "\"", "\\", "\\\\", "&", "|", "<", ">", "^", "%", "%OS%", "%1", "%*", "!", "(", ")", ",", ";", "=",
        "'", "/", "-", ":", "~", "\u{b}", "\u{a0}", "\u{142}", "\u{1F600}",
    ]);
    proptest::collection::vec(pieces, 0..7).prop_map(|pieces| pieces.concat())
}

/// `line` taken apart the way a program takes its own, by the call Windows has for it.
pub(crate) fn arguments_of(line: &str) -> Vec<String> {
    let wide: Vec<u16> = line.encode_utf16().chain(std::iter::once(0)).collect();
    let mut count = 0i32;
    // SAFETY: the line is ours, zero-terminated and outlives the call. The list it returns holds `count`
    // zero-terminated strings, read before the one allocation behind all of them is freed.
    unsafe {
        let list = CommandLineToArgvW(PCWSTR(wide.as_ptr()), &mut count);
        assert!(!list.is_null(), "Windows did not take the line apart: {line:?}");
        let taken = (0..count.unsigned_abs() as usize)
            .map(|i| (*list.add(i)).to_string().expect("the line was text, and so is every part of it"))
            .collect();
        LocalFree(Some(HLOCAL(list.cast())));
        taken
    }
}

/// Search for a value `holds` does not hold for, with exactly `config`.
///
/// For a property whose case costs a process or a session, which draws a share of the cases the others do.
/// The `proptest!` macro cannot give it one: since proptest 1.7 it reads the PROPTEST_ variables over the
/// configuration a test writes, so the weekly run's number of cases replaced the share it was divided by
/// (measured 2026-12-22, a property that asked for 20 cases was still running after 90). The integration tests
/// of chrono-cli have the same function (`tests/support/search_with.rs`).
pub(crate) fn search_with<S: Strategy>(
    config: ProptestConfig,
    strategy: S,
    holds: impl Fn(S::Value) -> Result<(), TestCaseError>,
) {
    if let Err(found) = TestRunner::new(config).run(&strategy, holds) {
        panic!("{found}");
    }
}

mod properties {
    use proptest::prelude::*;

    proptest! {
        /// The canary of the weekly run: red when CHRONO_SEARCH_CANARY is set, and a property that
        /// holds in every other run. Each part runs it first and stops if it does NOT see it fail,
        /// so a part that then finds nothing has shown it would have said so.
        #[test]
        fn the_canary_fails_only_when_asked_to(drawn in any::<u64>()) {
            let asked = std::env::var_os("CHRONO_SEARCH_CANARY").is_some();
            prop_assert!(!asked, "the canary failed, as it was asked to (drew {})", drawn);
        }
    }
}
