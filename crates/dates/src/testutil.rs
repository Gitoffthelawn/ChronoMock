// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
// MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Test-only helpers shared by more than one module's tests.

/// A file of the shipped catalogue (`catalogue/calendars`, `catalogue/presets`), so the golden tests run
/// against what actually ships (RELEASE-004): a typo in a holiday date, a wrong `valid_from` or a broken
/// observance rule fails them.
pub(crate) fn read_data(rel: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("catalogue").join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()))
}
