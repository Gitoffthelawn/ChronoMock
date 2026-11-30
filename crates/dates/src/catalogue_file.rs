//! A catalogue file - a calendar or a preset - read as JSON and judged in the words of whoever wrote it.
//!
//! Both kinds of file are written by hand and shared, calendars by outsiders on purpose. So a refusal
//! speaks JSON rather than Rust, a file holding a character that changes what a terminal shows is
//! refused, and a file whose id is not the name it was found by is refused too. The check that keeps
//! an id from being a path is here as well: an id names a catalogue file, never a path.

use serde::Deserialize;

/// Whether a catalogue id (calendar / preset) is safe to turn into a file name: non-empty and made
/// only of letters, digits, '-' and '_'. This rejects any path separator, '..', drive letter, or
/// ADS colon BEFORE the id becomes a path, so `--preset ../../secret` cannot read a file outside the
/// catalogue directory (docs/04 4.1 - a shared catalogue entry can never smuggle a path).
pub fn is_valid_catalogue_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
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
pub fn check_declared_id(kind: &str, file: impl std::fmt::Display, declared: &str, requested: &str) -> Result<(), String> {
    if declared.eq_ignore_ascii_case(requested) {
        return Ok(());
    }

    Err(format!(
        "{file} declares the {kind} id '{declared}', but it is found as '{requested}' - a {kind}'s id has to match its file name"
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
pub fn json_refusal(kind: &str, error: &serde_json::Error) -> String {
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
pub fn from_object<'de, T: Deserialize<'de>>(text: &'de str) -> serde_json::Result<T> {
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
pub fn refuse_hidden_characters(kind: &str, text: &str) -> Result<(), String> {
    let Ok(root) = serde_json::from_str::<serde_json::Value>(text) else {
        return Ok(());
    };
    let refusal = |place: String, at: usize, c: char| {
        format!(
            "{kind} file: {place} holds U+{:04X} at character {at} - a character that does not show as itself, which a {kind} cannot carry because it can change what a terminal shows. Remove it, or retype the text in an editor that shows hidden characters",
            c as u32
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
        let err = check_declared_id("calendar", path.display(), "pl", "other").expect_err("pl is not other");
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
}
