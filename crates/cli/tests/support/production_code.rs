//! Where the code that ships ends in a Rust source and its tests begin, for the guards that read the code.
//!
//! Included by each test file that needs it, so a helper no test calls shows up as dead code there.

/// The text up to the `#[cfg(test)] mod tests` block, or the whole text when it has none, so that a name
/// or a key a test makes up never counts as the program's.
///
/// The cut is anchored on the attribute AND `mod tests`: a `#[cfg(test)] mod testutil;` stands among the
/// module declarations at the top of `main.rs`, and a cut on the attribute alone threw the whole file away.
pub(crate) fn production_rust(text: &str) -> &str {
    let mut from = 0;
    while let Some(hit) = text[from..].find("#[cfg(test)]") {
        let at = from + hit;
        if after_test_attribute(&text[at + "#[cfg(test)]".len()..]).starts_with("mod tests") {
            return &text[..at];
        }
        from = at + "#[cfg(test)]".len();
    }
    text
}

/// What follows `#[cfg(test)]`, with its visibility taken off.
///
/// 🔴 Without this, `pub(crate) mod tests` - which a module writes when a sibling's tests share its
/// fakes - was not seen as a test module at all, and the whole of it counted as production. Its
/// mentions kept alive whatever they named. Found 2026-10-17 in `cdp/ws.rs`, when a helper that
/// only its tests call survived the scan and an identical one in another file did not.
pub(crate) fn after_test_attribute(text: &str) -> &str {
    let rest = text.trim_start();
    ["pub(crate) ", "pub(super) ", "pub "]
        .iter()
        .find_map(|visibility| rest.strip_prefix(visibility))
        .unwrap_or(rest)
}
