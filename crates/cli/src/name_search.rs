//! What `chrono services` and `chrono running` are asked: part of a name, and whether the answer is for a machine.

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct NameSearch {
    /// Part of a name to look for, in lower case. Without one the parts of Windows are left out.
    part: Option<String>,
    pub(crate) json: bool,
}

impl NameSearch {
    pub(crate) fn parse(args: &[String]) -> Result<NameSearch, String> {
        let mut json = false;
        let mut part = None;
        for arg in args {
            match arg.as_str() {
                "--json" => json = true,
                flag if flag.starts_with("--") => return Err(format!("unknown flag '{flag}'")),
                word if part.is_none() => part = Some(word.trim().to_lowercase()),
                word => return Err(format!("unexpected argument '{word}' - put a name with spaces in quotation marks")),
            }
        }
        Ok(NameSearch { part: part.filter(|word| !word.is_empty()), json })
    }

    /// The word looked for, or `None` for a list of everything that is not Windows.
    pub(crate) fn part(&self) -> Option<&str> {
        self.part.as_deref()
    }

    /// Whether one of `names` holds the word. Without a word everything does.
    pub(crate) fn finds<'a>(&self, names: impl IntoIterator<Item = &'a str>) -> bool {
        self.part().is_none_or(|part| names.into_iter().any(|name| name.to_lowercase().contains(part)))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use proptest::prelude::*;

    pub(crate) fn asked(words: &[&str]) -> NameSearch {
        NameSearch::parse(&words.iter().map(|word| word.to_string()).collect::<Vec<_>>()).expect("a list that can be asked for")
    }

    #[test]
    fn the_arguments_are_one_word_and_json() {
        assert_eq!(asked(&[]), NameSearch::default());
        assert_eq!(asked(&["SQL", "--json"]), NameSearch { part: Some("sql".into()), json: true });
        assert_eq!(asked(&["  "]), NameSearch::default());
        for refused in [&["my", "server"][..], &["--all"]] {
            assert!(NameSearch::parse(&refused.iter().map(|word| word.to_string()).collect::<Vec<_>>()).is_err(), "{refused:?}");
        }
        assert!(asked(&["sql"]).finds(["other", "MySQL80"]) && !asked(&["sql"]).finds(["other"]) && asked(&[]).finds([]));
    }

    proptest! {
        /// Whatever is typed is a word to look for or a refusal with words, and a word finds itself.
        #[test]
        fn whatever_is_typed_is_looked_for_or_refused(words in proptest::collection::vec("\\PC{0,20}", 0..4)) {
            match NameSearch::parse(&words) {
                Ok(search) => {
                    let said = words.iter().map(|word| word.trim()).find(|word| *word != "--json");
                    prop_assert!(said.is_none_or(|said| search.finds([said])), "{words:?}");
                }
                Err(why) => prop_assert!(!why.is_empty()),
            }
        }
    }
}
