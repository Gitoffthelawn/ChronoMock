//! A random property that draws a share of the cases the others draw.
//!
//! chrono-mech has the same function in its `src/search.rs`: a crate cannot reach another crate's test code.

use proptest::prelude::*;
use proptest::test_runner::TestRunner;

/// Search for a value `holds` does not hold for, with exactly `config`.
///
/// For a property whose case costs a process or a session, which draws a share of the cases the others do.
/// The `proptest!` macro cannot give it one: since proptest 1.7 it reads the PROPTEST_ variables over the
/// configuration a test writes, so the weekly run's number of cases replaced the share it was divided by
/// (measured 2026-12-22, a property that asked for 20 cases was still running after 90).
pub(crate) fn search_with<S: Strategy>(
    config: ProptestConfig,
    strategy: S,
    holds: impl Fn(S::Value) -> Result<(), TestCaseError>,
) {
    if let Err(found) = TestRunner::new(config).run(&strategy, holds) {
        panic!("{found}");
    }
}
