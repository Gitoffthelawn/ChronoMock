// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
// MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A catalogue file - a calendar or a preset - read as JSON and judged in the words of whoever wrote it.
//!
//! Both kinds of file are written by hand and shared, calendars by outsiders on purpose. So a refusal
//! speaks JSON rather than Rust, a file holding a character that changes what a terminal shows is
//! refused, and a file whose id is not the name it was found by is refused too. The check that keeps
//! an id from being a path is here as well: an id names a catalogue file, never a path.

use serde::Deserialize;

/// Why a catalogue file - a calendar, or a preset's file checks - is refused: which kind of fault it is,
/// and the sentence the program prints for it.
///
/// The sentence is written for the person who wrote the file, and it is the whole of what the program
/// says, so it stays the one place the words live. The kind is for a program that reads files it did
/// not write and has to tell a file it could fix from one it should leave out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogueError {
    kind: CatalogueErrorKind,
    message: String,
}

/// Which kind of fault refuses a catalogue file. More kinds may come with later versions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CatalogueErrorKind {
    /// The text is longer than [`MAX_CATALOGUE_BYTES`].
    TooLarge,
    /// The text holds a character that does not show as itself.
    HiddenCharacter,
    /// The text is not JSON, or not the shape of the file.
    Json,
    /// The file is written to a schema this build does not read.
    Schema,
    /// The file's id is not the name it was found by.
    IdMismatch,
    /// The file is read, and a value in it is refused: a rule outside the dates a year has, too many
    /// holidays, two holidays with one id.
    Invalid,
}

impl CatalogueError {
    pub(crate) fn new(kind: CatalogueErrorKind, message: impl Into<String>) -> Self {
        Self { kind, message: message.into() }
    }

    /// Which kind of fault it is.
    pub fn kind(&self) -> CatalogueErrorKind {
        self.kind
    }

    /// The sentence the program prints for it.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// The same fault, said to be in `file` - how a caller names the file it read, its path for one
    /// read from disk.
    pub(crate) fn in_file(self, file: impl std::fmt::Display) -> Self {
        Self { kind: self.kind, message: format!("{} (in {file})", self.message) }
    }
}

impl std::fmt::Display for CatalogueError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CatalogueError {}

/// Whether a catalogue id (calendar / preset) is safe to turn into a file name: non-empty and made
/// only of letters, digits, '-' and '_'. This rejects any path separator, '..', drive letter, or
/// ADS colon BEFORE the id becomes a path, so `--preset ../../secret` cannot read a file outside the
/// catalogue directory (docs/04 4.1 - a shared catalogue entry can never smuggle a path).
pub fn is_valid_catalogue_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// The largest catalogue file (calendar or preset) this library reads, in bytes.
///
/// Two hundred times the largest shipped one, and a bound rather than a judgement about what a file
/// should contain. Calendars are the one catalogue outsiders are invited to write, and a generated file,
/// or a text that is not a catalogue at all, should be refused by name rather than parsed whole: the
/// holiday and parameter counts bound the lists a file declares, not the length of its strings. The
/// program reads a file off disk against the same number and stops reading one byte past it.
pub const MAX_CATALOGUE_BYTES: usize = 4 * 1024 * 1024;

/// Refuse a catalogue text longer than [`MAX_CATALOGUE_BYTES`], before anything reads it.
pub(crate) fn refuse_oversized_text(kind: &str, text: &str) -> Result<(), CatalogueError> {
    if text.len() > MAX_CATALOGUE_BYTES {
        return Err(CatalogueError::new(
            CatalogueErrorKind::TooLarge,
            format!("{kind} text is {} bytes, past the {MAX_CATALOGUE_BYTES}-byte limit for a catalogue file", text.len()),
        ));
    }
    Ok(())
}

/// Refuse a catalogue file whose `id` is not the name it was found by (R4-N37, the owner's decision
/// R4-D14).
///
/// The lookup goes by file name and the report quotes the id inside, so `other.json` declaring `pl`
/// was loaded as `--calendar other` and signed its answers "(pl)" - a business-day result attributed
/// to a calendar nobody asked for. The window drops such a preset from its list the same way it drops
/// any file it cannot use, so both surfaces show one catalogue. Compared without case, because that
/// is how Windows matches the file name: `--calendar PL` finds `pl.json`, and refusing it as a mismatch
/// would name a file name that is not on disk.
///
/// `file` is how the refusal names the file - its path, for a file read from disk.
pub fn check_declared_id(
    kind: &str,
    file: impl std::fmt::Display,
    declared: &str,
    requested: &str,
) -> Result<(), CatalogueError> {
    if declared.eq_ignore_ascii_case(requested) {
        return Ok(());
    }

    Err(CatalogueError::new(
        CatalogueErrorKind::IdMismatch,
        format!(
            "{file} declares the {kind} id '{declared}', but it is found as '{requested}' - a {kind}'s id has to match its file name"
        ),
    ))
}

/// serde's own words for a shape, as the person who wrote the file would put them. Checked in order,
/// each one replaced wherever it stands.
const SERDE_WORDS: [(&str, &str); 9] = [
    // A step written as its bare name, `"snap"` where `{"snap": "end-of-month"}` belongs. Only a preset
    // step can produce it: the one enum in either reader whose variants carry a value.
    (
        "invalid type: unit variant, expected newtype variant",
        "invalid type: a step name on its own, expected the name with its value, like {\"snap\": \"end-of-month\"}",
    ),
    // A rule's `type` or a step's key that names nothing this build knows, and a rule `type` that is not
    // a text at all. "Variant" is the Rust word for both - found by the search in step 2d.
    ("unknown variant", "unknown name"),
    ("expected variant identifier", "expected a name, written as text"),
    ("invalid type: map", "invalid type: object"),
    ("invalid type: sequence", "invalid type: list"),
    ("expected a sequence", "expected a list"),
    ("expected i64", "expected a whole number"),
    ("expected i32", "expected a whole number"),
    ("expected u32", "expected a whole number, zero or more"),
];

/// A JSON refusal of a catalogue file - a preset or a calendar - in the words of whoever wrote it.
///
/// 🔴 serde names what it expected by the RUST TYPE it was building: "expected struct PresetTextDto",
/// "data did not match any variant of untagged enum BaseDto", "expected u32". That sentence went
/// straight to the CLI and to the window's list of skipped files, in front of somebody who wrote JSON
/// and has never seen the code. Every DTO carries its own `expecting` text for its half of it, and the
/// rest of serde's vocabulary, which no attribute reaches, is translated here.
///
/// The place in the file moves to the front, where it does not run on from a JSON example. And a list
/// given where an object belongs is called that: serde reads a struct from a list too, by position, so
/// it complained about a LENGTH ("invalid length 0, expected struct PresetDto with 9 elements") and
/// told the author that a preset could be an array.
pub(crate) fn json_refusal(kind: &str, error: &serde_json::Error) -> String {
    let full = error.to_string();
    let at = format!(" at line {} column {}", error.line(), error.column());
    // serde_json counts the characters read before the error, so a file refused on its very first
    // character - a list where an object belongs - comes back as column 0, which no editor shows.
    let (said, place) = match full.strip_suffix(&at) {
        Some(said) if error.line() > 0 => (said, format!(" at line {}, column {}", error.line(), error.column().max(1))),
        _ => (full.as_str(), String::new()),
    };
    let mut said = match said.strip_prefix("invalid length ").and_then(|rest| rest.split_once(", expected ")) {
        Some((_, expected)) => format!("invalid type: list, expected {expected}"),
        None => said.to_string(),
    };
    for (theirs, ours) in SERDE_WORDS {
        said = said.replace(theirs, ours);
    }

    // serde quotes an unknown field or variant as it found it, and two kinds of file reach this
    // sentence without [`refuse_hidden_characters`] having seen every text in them: one that is not
    // JSON at all, read up to the field before the fault, and one with a key given twice, whose first
    // value the walk never holds. A hidden character in such a quote is written as its code.
    format!("bad {kind} JSON{place}: {}", crate::text::escape_hidden(&said))
}

/// A catalogue file's top level, which answers a struct only from an object.
///
/// serde reads a struct from a list too, by position, so a preset file holding nine values in field order
/// loaded as a preset, and a file holding a LIST of presets - the likelier mistake - was read as one
/// preset whose `schema` was the first object, and refused with "expected a string" (found in review,
/// measured on the binary). The derived `Deserialize` of a struct asks for a struct, and serde_json answers
/// that from an object or a list. This answers it from an object alone, so a list is refused in the
/// struct's own words at the list's place. Only the top level: a nested object written as a list, in field
/// order, is still read by position - wrapping every nested value would mean wrapping all of serde's access
/// traits, for a shape nobody writes by accident.
struct ObjectOnly<'a, 'de>(&'a mut serde_json::Deserializer<serde_json::de::StrRead<'de>>);

impl<'de> serde::Deserializer<'de> for ObjectOnly<'_, 'de> {
    type Error = serde_json::Error;

    fn deserialize_any<V: serde::de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        serde::Deserializer::deserialize_any(self.0, visitor)
    }

    fn deserialize_struct<V: serde::de::Visitor<'de>>(
        self,
        _name: &'static str,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        serde::Deserializer::deserialize_map(self.0, visitor)
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf option unit
        unit_struct newtype_struct seq tuple tuple_struct map enum identifier ignored_any
    }
}

/// A catalogue file read as `T`, its top level as an object only (see [`ObjectOnly`]), and nothing after it.
pub(crate) fn from_object<'de, T: Deserialize<'de>>(text: &'de str) -> serde_json::Result<T> {
    let mut reader = serde_json::Deserializer::from_str(text);
    let value = T::deserialize(ObjectOnly(&mut reader))?;
    reader.end()?;
    Ok(value)
}

/// Refuse a catalogue file - a calendar or a preset - that holds a character which does not show as
/// itself anywhere in it, in a text or in a key (R5-B1, [`crate::text::is_hidden_char`]).
///
/// Catalogue files are written to be shared, calendars by outsiders on purpose, and their texts reach a
/// terminal and the evidence a tester quotes. A preset whose `explains` held a carriage return and an
/// erase-line sequence printed a fake `result:` line over the real one, measured. Refused rather than
/// escaped when printed, because none of these characters has an honest use in a one-line name and
/// none of the shipped files holds one. The whole document is walked, before the typed read: many
/// refusals quote what the file says (an unknown schema, a value of `observed`, serde's unknown field),
/// so a check of the known text fields alone would still let such a character out through an error
/// message. A file that is not JSON at all passes here and the typed read names what is wrong with it,
/// in [`json_refusal`], which writes such a character as its code.
pub(crate) fn refuse_hidden_characters(kind: &str, text: &str) -> Result<(), CatalogueError> {
    let Ok(root) = serde_json::from_str::<serde_json::Value>(text) else {
        return Ok(());
    };
    let refusal = |place: String, at: usize, c: char| {
        CatalogueError::new(
            CatalogueErrorKind::HiddenCharacter,
            format!(
                "{kind} file: {place} holds U+{:04X} at character {at} - a character that does not show as itself, which a {kind} cannot carry because it can change what a terminal shows. Remove it, or retype the text in an editor that shows hidden characters",
                c as u32
            ),
        )
    };
    let mut pending = vec![(String::new(), &root)];
    while let Some((path, value)) = pending.pop() {
        match value {
            serde_json::Value::String(s) => {
                if let Some((at, c)) = crate::text::first_hidden_char(s) {
                    return Err(refusal(format!("the text {}", json_place(&path)), at, c));
                }
            }
            serde_json::Value::Array(items) => {
                pending.extend(items.iter().enumerate().rev().map(|(i, item)| (format!("{path}[{i}]"), item)));
            }
            serde_json::Value::Object(map) => {
                for (key, item) in map.iter().rev() {
                    if let Some((at, c)) = crate::text::first_hidden_char(key) {
                        return Err(refusal(format!("a key {}", json_place(&path)), at, c));
                    }
                    pending.push((json_child(&path, key), item));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Where in a catalogue file a JSON path points, as a refusal says it.
fn json_place(path: &str) -> String {
    if path.is_empty() { "at the top level".to_string() } else { format!("in `{path}`") }
}

/// The path of `key` inside the object at `path`, written the way the file's author reads it.
fn json_child(path: &str, key: &str) -> String {
    if path.is_empty() { key.to_string() } else { format!("{path}.{key}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R4-N37, the owner's decision R4-D14: a catalogue file's id is the name it is found by. The
    /// comparison ignores case, because the lookup does: `--calendar PL` finds `pl.json`.
    #[test]
    fn a_declared_id_other_than_the_file_name_is_refused() {
        let path = std::path::Path::new("calendars").join("other.json");
        let err = check_declared_id("calendar", path.display(), "pl", "other").expect_err("pl is not other").to_string();
        assert!(err.contains("'pl'") && err.contains("'other'"), "both ids are named: {err}");
        assert!(err.contains("other.json"), "and the file: {err}");
        check_declared_id("calendar", path.display(), "pl", "PL").expect("case is how Windows matches a file name");
    }

    #[test]
    fn catalogue_id_rejects_path_traversal() {
        // A catalogue id must never become a path escape: separators, '..', a drive colon, or empty
        // are refused before the id is turned into a file name (docs/04 4.1).
        assert!(is_valid_catalogue_id("month-end"));
        assert!(is_valid_catalogue_id("us_banking"));
        assert!(is_valid_catalogue_id("year-2038"));
        assert!(!is_valid_catalogue_id(""));
        assert!(!is_valid_catalogue_id(".."));
        assert!(!is_valid_catalogue_id("../secret"));
        assert!(!is_valid_catalogue_id("a/b"));
        assert!(!is_valid_catalogue_id("a\\b"));
        assert!(!is_valid_catalogue_id("c:evil"));
    }

    /// The guard behind both halves of finding (g): every DTO of a file people write by hand says what it
    /// expects in the file's words. Without `expecting`, a DTO added later would put its Rust name back in
    /// front of the author on the first wrong type, and no test of today's positions would notice.
    #[test]
    fn every_dto_of_a_hand_written_file_names_what_it_expects() {
        for (file, source, at_least) in [("calendar_file.rs", include_str!("calendar_file.rs"), 5), ("preset.rs", include_str!("preset.rs"), 9)] {
            let lines: Vec<&str> = source.lines().collect();
            let mut derives = 0;
            for (at, line) in lines.iter().enumerate() {
                if !(line.trim_start().starts_with("#[derive(") && line.contains("Deserialize")) {
                    continue;
                }
                derives += 1;
                let attributes: Vec<&str> = lines[at..]
                    .iter()
                    .take_while(|l| !l.contains("struct ") && !l.contains("enum "))
                    .copied()
                    .collect();
                assert!(
                    attributes.iter().any(|l| l.contains("expecting = ")),
                    "{file}:{}: a DTO without `expecting` - serde would name its Rust type to the author",
                    at + 1
                );
            }
            assert!(derives >= at_least, "{file}: found {derives} DTOs, expected at least {at_least} - is the scan reading the file?");
        }
    }

    mod properties {
        use super::*;
        use crate::calendar_file::calendar_from_text;
        use proptest::prelude::*;

        /// Characters that do not show as themselves, by name and written as numbers: both ends of
        /// the control ranges and the ones a terminal acts on, the format characters of the measured
        /// attacks, the two separators and format characters past the first plane.
        const HIDDEN: [u32; 30] = [
            0x00, 0x09, 0x0A, 0x0D, 0x1B, 0x1F, 0x7F, 0x80, 0x9B, 0x9F, 0xAD, 0x061C, 0x200B, 0x200E, 0x200F,
            0x202A, 0x202E, 0x2060, 0x2064, 0x2066, 0x206F, 0x2028, 0x2029, 0xFEFF, 0xFFF9, 0xFFFB, 0x1D173,
            0xE0001, 0xE0020, 0xE007F,
        ];

        /// Characters that show: ASCII with the two JSON has to escape, letters of the catalogues'
        /// languages, a combining mark, an emoji, and the neighbours of the hidden ranges.
        const SHOWN: [u32; 18] = [
            0x41, 0x7A, 0x20, 0x22, 0x5C, 0x7E, 0x0105, 0x015B, 0x0436, 0x6708, 0x0301, 0x1F600, 0xAC, 0xAE, 0x200A,
            0x2010, 0x2070, 0xFEFE,
        ];

        /// Keys a catalogue file is read by, so a drawn tree also reaches the fields a typed read
        /// quotes.
        const FIELDS: [&str; 12] =
            ["schema", "id", "name", "en", "local", "weekend", "holidays", "rule", "applies_to", "moment", "base", "steps"];

        fn is_hidden(c: char) -> bool {
            HIDDEN.contains(&(c as u32))
        }

        fn drawn_text(hidden_weight: u32) -> impl Strategy<Value = String> {
            let character = prop_oneof![
                8 => prop::sample::select(SHOWN.to_vec()),
                hidden_weight => prop::sample::select(HIDDEN.to_vec()),
            ];
            prop::collection::vec(character, 0..6)
                .prop_map(|codes| codes.into_iter().map(|code| char::from_u32(code).expect("a scalar value")).collect())
        }

        /// A JSON document as a catalogue file may hold one.
        #[derive(Debug, Clone)]
        enum Tree {
            Text(String),
            Number(i64),
            Flag(bool),
            Nothing,
            List(Vec<Tree>),
            Object(std::collections::BTreeMap<String, Tree>),
        }

        fn tree() -> impl Strategy<Value = Tree> {
            let leaf = prop_oneof![
                4 => drawn_text(1).prop_map(Tree::Text),
                1 => any::<i64>().prop_map(Tree::Number),
                1 => any::<bool>().prop_map(Tree::Flag),
                1 => Just(Tree::Nothing),
            ];
            let key = prop_oneof![2 => prop::sample::select(FIELDS.to_vec()).prop_map(str::to_string), 1 => drawn_text(1)];
            leaf.prop_recursive(4, 32, 4, move |inner| {
                prop_oneof![
                    prop::collection::vec(inner.clone(), 0..4).prop_map(Tree::List),
                    prop::collection::btree_map(key.clone(), inner, 0..4).prop_map(Tree::Object),
                ]
            })
        }

        /// A text as JSON writes it: the quote, the backslash and every control character escaped,
        /// and with `ascii` every other character outside ASCII too, past the first plane as two
        /// UTF-16 halves - the way a shared file may carry it.
        fn write_text(text: &str, ascii: bool, out: &mut String) {
            out.push('"');
            for c in text.chars() {
                match c {
                    '"' => out.push_str("\\\""),
                    '\\' => out.push_str("\\\\"),
                    c if (c as u32) < 0x20 || (ascii && !c.is_ascii()) => {
                        let mut halves = [0u16; 2];
                        for half in c.encode_utf16(&mut halves) {
                            out.push_str(&format!("\\u{half:04x}"));
                        }
                    }
                    c => out.push(c),
                }
            }
            out.push('"');
        }

        fn write_tree(tree: &Tree, ascii: bool, out: &mut String) {
            match tree {
                Tree::Text(text) => write_text(text, ascii, out),
                Tree::Number(n) => out.push_str(&n.to_string()),
                Tree::Flag(flag) => out.push_str(&flag.to_string()),
                Tree::Nothing => out.push_str("null"),
                Tree::List(items) => {
                    out.push('[');
                    for (i, item) in items.iter().enumerate() {
                        if i > 0 {
                            out.push(',');
                        }
                        write_tree(item, ascii, out);
                    }
                    out.push(']');
                }
                Tree::Object(map) => {
                    out.push('{');
                    for (i, (key, item)) in map.iter().enumerate() {
                        if i > 0 {
                            out.push(',');
                        }
                        write_text(key, ascii, out);
                        out.push(':');
                        write_tree(item, ascii, out);
                    }
                    out.push('}');
                }
            }
        }

        /// Where a hidden character stands, as a refusal names it: the place, the code point and the
        /// position in characters from 1 - for every text and key of `tree` that holds one.
        fn hidden_places(tree: &Tree, path: &str, found: &mut Vec<String>) {
            let place = if path.is_empty() { "at the top level".to_string() } else { format!("in `{path}`") };
            let first_hidden = |text: &str| text.chars().enumerate().find(|&(_, c)| is_hidden(c)).map(|(at, c)| (at + 1, c as u32));
            match tree {
                Tree::Text(text) => {
                    if let Some((at, code)) = first_hidden(text) {
                        found.push(format!("the text {place} holds U+{code:04X} at character {at} "));
                    }
                }
                Tree::List(items) => {
                    for (i, item) in items.iter().enumerate() {
                        hidden_places(item, &format!("{path}[{i}]"), found);
                    }
                }
                Tree::Object(map) => {
                    for (key, item) in map {
                        if let Some((at, code)) = first_hidden(key) {
                            found.push(format!("a key {place} holds U+{code:04X} at character {at} "));
                        }
                        let child = if path.is_empty() { key.clone() } else { format!("{path}.{key}") };
                        hidden_places(item, &child, found);
                    }
                }
                Tree::Number(_) | Tree::Flag(_) | Tree::Nothing => {}
            }
        }

        proptest! {
            /// R5-B1. A catalogue file holding a character that does not show as itself, in any text or
            /// key at any depth, written as itself or as an escape, is refused by its place, its code
            /// point and its position - and a file without one is not. The place named is one where
            /// such a character stands, whichever the walk meets first.
            ///
            /// And no refusal of a calendar or a preset carries such a character as itself: a file cut
            /// short is not JSON, and one with a key given twice hides its first value from the walk, so
            /// what the typed read quotes from them is written as codes.
            #[test]
            fn a_hidden_character_anywhere_is_refused_by_its_place_and_never_repeated(
                tree in tree(),
                ascii in any::<bool>(),
                cut in any::<prop::sample::Index>(),
                hidden in drawn_text(3),
            ) {
                let mut text = String::new();
                write_tree(&tree, ascii, &mut text);
                let mut places = Vec::new();
                hidden_places(&tree, "", &mut places);
                match refuse_hidden_characters("drawn", &text) {
                    Ok(()) => prop_assert!(places.is_empty(), "{:?} passed, holding {:?}", text, places),
                    Err(refusal) => prop_assert!(
                        places.iter().any(|place| refusal.message().contains(place.as_str())),
                        "{:?}: {} - the places that hold one: {:?}", text, refusal, places
                    ),
                }

                let ends: Vec<usize> = text.char_indices().map(|(at, _)| at).chain([text.len()]).collect();
                let short = text[..ends[cut.index(ends.len())]].to_string();
                // The first `name` is a text where both readers want an object, so the typed read
                // quotes it - and only the second is in the document the walk sees.
                let mut twice = String::from(r#"{"schema":"chronomock.calendar/1","name":"#);
                write_text(&hidden, ascii, &mut twice);
                twice.push_str(r#","name":"#);
                twice.push_str(&text);
                twice.push('}');
                for file in [&short, &twice] {
                    let refusals = [
                        calendar_from_text(file).err().map(|e| e.to_string()),
                        crate::preset::parse_preset(file).err().map(|e| e.message().to_string()),
                    ];
                    for refusal in refusals.into_iter().flatten() {
                        prop_assert!(!refusal.chars().any(is_hidden), "{:?} is refused with a hidden character: {:?}", file, refusal);
                    }
                }
            }
        }

        /// What a field of a catalogue file holds, as docs/04 writes the two schemas - restated here as
        /// the contract, not read from the DTOs it checks.
        #[derive(Debug, Clone, Copy, PartialEq)]
        enum Holds {
            /// The file itself: an object, and a list there is refused like any other kind.
            File,
            Text,
            /// A whole number in this range.
            Number(i128, i128),
            Flag,
            List,
            Object,
            /// A preset's base: a keyword or an object.
            TextOrObject,
            /// A preset step: an object with one key.
            Step,
            /// A default, a text in a language other than English, a field a preset does not read.
            Anything,
        }

        const I64: Holds = Holds::Number(i64::MIN as i128, i64::MAX as i128);

        const I32: Holds = Holds::Number(i32::MIN as i128, i32::MAX as i128);

        const U32: Holds = Holds::Number(0, u32::MAX as i128);

        /// The calendar schema (docs/04 section 5), field by field, with `[]` for any item of a list.
        /// `None` for a path the schema does not have - a calendar refuses every unknown field.
        fn calendar_field(path: &[&str]) -> Option<(Holds, bool)> {
            use Holds::{File, List, Object, Text};
            Some(match path {
                [] => (File, false),
                ["schema" | "id" | "country" | "observed" | "law_as_of" | "source"] => (Text, false),
                ["stability" | "subregion"] => (Text, true),
                ["name" | "note"] | ["holidays", "[]", "rule", "move_if"] => (Object, true),
                ["name", "en" | "local"] | ["note", "en"] | ["holidays", "[]", "name", "en" | "local"] => (Text, false),
                ["name" | "note", "pl"] | ["holidays", "[]", "name", "pl"] => (Text, true),
                ["holidays", "[]", "rule", "move_if", _] => (I32, false),
                ["holidays", "[]", "every_years"] => (U32, true),
                ["holidays", "[]", "not_in_years"] => (List, true),
                ["holidays", "[]", "not_in_years", "[]"] => (I64, false),
                ["weekend"] | ["holidays"] => (List, false),
                ["weekend", "[]"] => (Text, false),
                ["valid_from"] => (I64, false),
                ["holidays", "[]"] | ["holidays", "[]", "name" | "rule"] => (Object, false),
                ["holidays", "[]", "id" | "source"] | ["holidays", "[]", "rule", "type" | "weekday"] => (Text, false),
                ["holidays", "[]", "rule", "month" | "day"] => (U32, false),
                ["holidays", "[]", "rule", "order" | "offset"] => (I32, false),
                ["holidays", "[]", "valid_from" | "valid_to"] => (I64, true),
                _ => return None,
            })
        }

        /// The preset schema (docs/04 section 4.2). A preset reads past the fields it does not know,
        /// so everything outside the table holds anything.
        fn preset_field(path: &[&str]) -> (Holds, bool) {
            use Holds::{Anything, File, Flag, List, Object, Step, Text, TextOrObject};
            match path {
                [] => (File, false),
                ["schema" | "id" | "applies_to"] => (Text, false),
                ["name" | "explains"] | ["moment"] | ["parameters", "[]"] => (Object, false),
                ["name" | "explains", "en"] | ["parameters", "[]", "label", "en"] => (Text, false),
                ["parameters"] | ["moment", "steps"] => (List, false),
                ["parameters", "[]", "id" | "type"] => (Text, false),
                ["parameters", "[]", "label"] | ["time_mode"] => (Object, true),
                ["parameters", "[]", "default_hint"] | ["market"] => (Text, true),
                ["moment", "base"] => (TextOrObject, false),
                ["moment", "base", "absolute" | "absolute_utc" | "parameter"] => (Text, true),
                ["moment", "steps", "[]"] => (Step, false),
                ["moment", "steps", "[]", "shift"] => (Object, false),
                ["moment", "steps", "[]", "shift", "sign" | "unit" | "parameter"] => (Text, true),
                ["moment", "steps", "[]", "shift", "amount"] | ["time_mode", "multiplier"] => (I64, true),
                ["moment", "steps", "[]", "set_time" | "snap" | "nearest" | "zone"] => (Text, false),
                ["time_mode", "scale_duration_clock"] => (Flag, false),
                _ => (Anything, false),
            }
        }

        /// Whether a reader of this field has to refuse `value`. A null where the field may be left out
        /// is the field left out. A list where a nested object belongs is read by position (the note on
        /// `ObjectOnly`), so nothing is claimed for it, while the file itself as a list is refused.
        fn must_refuse(holds: Holds, optional: bool, value: &serde_json::Value) -> bool {
            use serde_json::Value;
            if holds == Holds::Anything || (optional && value.is_null()) {
                return false;
            }
            match (holds, value) {
                (Holds::Object | Holds::TextOrObject | Holds::Step, Value::Array(_)) => false,
                (Holds::File | Holds::Object | Holds::TextOrObject | Holds::Step, Value::Object(_))
                | (Holds::Text | Holds::TextOrObject, Value::String(_))
                | (Holds::Flag, Value::Bool(_))
                | (Holds::List, Value::Array(_)) => false,
                (Holds::Number(low, high), Value::Number(n)) => {
                    let whole = n.as_i64().map(i128::from).or_else(|| n.as_u64().map(i128::from));
                    !whole.is_some_and(|n| (low..=high).contains(&n))
                }
                _ => true,
            }
        }

        /// What serde says in the words of the Rust it builds - none of it may reach the person who
        /// wrote the file (finding (g) of PR A). A variant is the Rust name of a rule type and of a step,
        /// and a word of the preset schema too (a parameter type, `unknown variant 'x'` of its label), so
        /// only serde's phrases are listed - serde quotes a name with backticks.
        const RUST_WORDS: [&str; 18] = [
            "Dto", "struct ", "enum ", "i64", "i32", "u32", "u64", "sequence", "map", "invalid length", "untagged",
            "newtype", "unknown variant `", "unit variant", "variant identifier", "variant of", "Option", "unit value",
        ];

        /// What a JSON parser says of text that is not JSON. Every file here is JSON, so a refusal in
        /// these words sends its author looking for a missing comma that is not there.
        const NOT_JSON_WORDS: [&str; 6] =
            ["expected value", "EOF while parsing", "trailing c", "key must be a string", "expected `,`", "expected `:`"];

        /// A value of each kind JSON has, with the edges of every width a field is read in.
        fn replacement() -> impl Strategy<Value = serde_json::Value> {
            let past_i64_low: serde_json::Value = serde_json::from_str("-9223372036854775809").expect("a number");
            prop::sample::select(vec![
                serde_json::json!(""),
                serde_json::json!("x"),
                serde_json::json!("2002"),
                serde_json::json!(0),
                serde_json::json!(-1),
                serde_json::json!(13),
                serde_json::json!(2_147_483_648_i64),
                serde_json::json!(4_294_967_296_i64),
                serde_json::json!(9_223_372_036_854_775_808_u64),
                past_i64_low,
                serde_json::json!(1.5),
                serde_json::json!(2.0),
                serde_json::json!(true),
                serde_json::json!(null),
                serde_json::json!([]),
                serde_json::json!(["x"]),
                serde_json::json!([1]),
                serde_json::json!({}),
            ])
        }

        /// Every catalogue file that ships, read once: whether it is a calendar, and its document.
        fn shipped() -> &'static [(bool, serde_json::Value)] {
            static SHIPPED: std::sync::OnceLock<Vec<(bool, serde_json::Value)>> = std::sync::OnceLock::new();
            SHIPPED.get_or_init(|| {
                let mut files = Vec::new();
                for (folder, calendar) in [("calendars", true), ("presets", false)] {
                    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("catalogue").join(folder);
                    let mut paths: Vec<_> = std::fs::read_dir(&dir).expect("a shipped folder").map(|e| e.expect("an entry").path()).collect();
                    paths.sort();
                    for path in paths.into_iter().filter(|p| p.extension().is_some_and(|x| x == "json")) {
                        let text = std::fs::read_to_string(&path).expect("a shipped file");
                        files.push((calendar, serde_json::from_str(&text).expect("a shipped file is JSON")));
                    }
                }
                assert!(files.len() >= 17, "the shipped catalogue looks empty: {}", files.len());
                files
            })
        }

        /// Every place in `value`, as the keys and list positions that reach it.
        fn places(value: &serde_json::Value, path: &mut Vec<String>, found: &mut Vec<Vec<String>>) {
            found.push(path.clone());
            let children: Vec<(String, &serde_json::Value)> = match value {
                serde_json::Value::Array(items) => items.iter().enumerate().map(|(i, item)| (i.to_string(), item)).collect(),
                serde_json::Value::Object(map) => map.iter().map(|(key, item)| (key.clone(), item)).collect(),
                _ => Vec::new(),
            };
            for (step, child) in children {
                path.push(step);
                places(child, path, found);
                path.pop();
            }
        }

        /// The place written as the schema tables read it: a list position as `[]`.
        fn schema_path<'a>(document: &serde_json::Value, path: &'a [String]) -> Vec<&'a str> {
            let mut at = document;
            let mut words = Vec::new();
            for step in path {
                if let serde_json::Value::Array(items) = at {
                    words.push("[]");
                    at = &items[step.parse::<usize>().expect("a list position")];
                } else {
                    words.push(step.as_str());
                    at = &at[step.as_str()];
                }
            }
            words
        }

        fn replace(document: &mut serde_json::Value, path: &[String], value: serde_json::Value) {
            let mut at = document;
            for step in path {
                at = match at {
                    serde_json::Value::Array(items) => &mut items[step.parse::<usize>().expect("a list position")],
                    other => &mut other[step.as_str()],
                };
            }
            *at = value;
        }

        proptest! {
            /// Finding (g) of PR A, for any place in any shipped file. A value of another kind than the
            /// field holds, or a number past the width it is read in, is refused - and no refusal of a
            /// catalogue file speaks of Rust types, while one that names a place in the file names a
            /// line and a column an editor shows.
            #[test]
            fn a_wrong_kind_anywhere_is_refused_in_the_files_own_words(
                which in any::<prop::sample::Index>(),
                at in any::<prop::sample::Index>(),
                value in replacement(),
            ) {
                let (calendar, original) = which.get(shipped());
                let mut found = Vec::new();
                places(original, &mut Vec::new(), &mut found);
                let path = at.get(&found);
                let words = schema_path(original, path);
                let (holds, optional) = if *calendar {
                    calendar_field(&words).ok_or_else(|| TestCaseError::fail(format!("{words:?} is not in the calendar schema table")))?
                } else {
                    preset_field(&words)
                };
                let mut document = original.clone();
                replace(&mut document, path, value.clone());
                let text = document.to_string();
                let (kind, read) = if *calendar {
                    ("calendar", calendar_from_text(&text).err().map(|e| e.to_string()))
                } else {
                    ("preset", crate::preset::parse_preset(&text).err().map(|e| e.message().to_string()))
                };
                if must_refuse(holds, optional, &value) {
                    prop_assert!(read.is_some(), "{}: {:?} at {:?} ({:?}) was read", kind, value, words, holds);
                }
                let Some(refusal) = read else { return Ok(()) };
                for word in RUST_WORDS.iter().chain(&NOT_JSON_WORDS) {
                    prop_assert!(!refusal.contains(word), "{} at {:?}: says {:?} - {}", kind, words, word, refusal);
                }
                if let Some(rest) = refusal.strip_prefix(&format!("bad {kind} JSON")) {
                    let place = rest.split_once(": ").map_or(rest, |(place, _)| place);
                    let column = place.strip_prefix(" at line ").and_then(|p| p.split_once(", column ")).map(|(_, c)| c);
                    prop_assert!(
                        place.is_empty() || column.and_then(|c| c.parse::<u64>().ok()).is_some_and(|c| c >= 1),
                        "{} at {:?}: the place is not one an editor shows - {}", kind, words, refusal
                    );
                }
            }
        }
    }
}
