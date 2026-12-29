//! How Windows compares names: files, programs and services alike.

/// A path as the file system compares it: without regard to case, one character for one. A character
/// whose upper case is longer than itself (the sharp s) stays as it is, because the file system maps
/// one character to one and would not take two names that differ there for the same file.
pub(crate) fn fold_case(path: &str) -> String {
    path.chars()
        .map(|c| {
            let mut upper = c.to_uppercase();
            match (upper.next(), upper.next()) {
                (Some(one), None) => one,
                _ => c,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn case_folds_one_character_for_one() {
        assert_eq!(fold_case(r"C:\Données\Ärger.exe"), fold_case(r"c:\DONNÉES\ÄRGER.EXE"));
        assert_ne!(fold_case("stra\u{df}e.exe"), fold_case("STRASSE.EXE"), "one character became two");
    }
}
