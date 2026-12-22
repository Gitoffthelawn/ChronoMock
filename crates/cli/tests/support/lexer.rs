//! Where a comment or a literal of a Rust or C# source starts and ends, for the guards that read the
//! repository's code. One lexer, because two copies of a simpler one drifted: the network guard's took a
//! line beginning with `*` for the inside of a comment, and a socket stored through a reference passed it
//! (measured 2026-12-22).
//!
//! Included by each test file that reads code, so each test binary carries its own.

/// A Rust or C# source with every comment turned into spaces and its newlines kept, so what is left is
/// code, line for line. The literals go the same way unless `keep_literals` asks for them: a scan for a
/// name that also counts inside a string (a DLL to load, a function to look up) reads them.
pub(crate) fn code_mask(text: &str, csharp: bool, keep_literals: bool) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = chars.clone();
    let mut i = 0;
    while i < chars.len() {
        let skipped = if chars[i].is_alphanumeric() || chars[i] == '_' {
            let end = run_end(&chars, i);
            let word: String = chars[i..end].iter().collect();
            let Some(after) = (!csharp).then(|| rust_prefixed_literal(&chars, end, &word)).flatten() else {
                i = end;
                continue;
            };
            after
        } else if let Some(end) = skipped_at(&chars, i, csharp) {
            end
        } else {
            i += 1;
            continue;
        };
        // Only a comment starts with a slash, every literal starts with a quote or a prefix.
        if chars[i] == '/' || !keep_literals {
            for c in &mut out[i..skipped.min(chars.len())] {
                if *c != '\n' {
                    *c = ' ';
                }
            }
        }
        i = skipped;
    }
    out.into_iter().collect()
}

/// The end of the letters, digits and underscores starting at `from`.
pub(crate) fn run_end(chars: &[char], from: usize) -> usize {
    chars[from..].iter().position(|c| !(c.is_alphanumeric() || *c == '_')).map_or(chars.len(), |p| from + p)
}

/// Where a comment or a literal that starts at `i` ends, or `None` when nothing to skip starts there.
pub(crate) fn skipped_at(chars: &[char], i: usize, csharp: bool) -> Option<usize> {
    let at = |k: usize| chars.get(k).copied().unwrap_or('\0');
    match (at(i), at(i + 1)) {
        ('/', '/') => Some(chars[i..].iter().position(|&c| c == '\n').map_or(chars.len(), |p| i + p)),
        ('/', '*') => Some(block_comment_end(chars, i, !csharp)),
        ('"', _) if csharp => Some(cs_string_end(chars, i, false, false)),
        ('"', _) => Some(escaped_end(chars, i + 1, '"')),
        ('\'', _) => Some(char_or_lifetime_end(chars, i)),
        ('@' | '$', _) if csharp => cs_prefixed_string_end(chars, i),
        _ => None,
    }
}

/// The end of a block comment, nested when the language nests them (Rust does, C# does not).
fn block_comment_end(chars: &[char], from: usize, nested: bool) -> usize {
    let mut depth = 0usize;
    let mut j = from;
    while j + 1 < chars.len() {
        match (chars[j], chars[j + 1]) {
            ('/', '*') if nested || depth == 0 => {
                depth += 1;
                j += 2;
            }
            ('*', '/') => {
                depth -= 1;
                j += 2;
                if depth == 0 {
                    return j;
                }
            }
            _ => j += 1,
        }
    }
    chars.len()
}

/// The end of a literal closed by `quote`, where a backslash escapes the next character.
fn escaped_end(chars: &[char], from: usize, quote: char) -> usize {
    let mut j = from;
    while j < chars.len() {
        match chars[j] {
            '\\' => j += 2,
            c if c == quote => return j + 1,
            _ => j += 1,
        }
    }
    chars.len()
}

/// A character literal - `'x'`, `'\n'`, `'\''` - or, in Rust, the quote of a lifetime or a label,
/// which is only the quote itself: the name after it is read as a name.
fn char_or_lifetime_end(chars: &[char], i: usize) -> usize {
    match (chars.get(i + 1), chars.get(i + 2)) {
        (Some('\\'), _) => escaped_end(chars, i + 1, '\''),
        (Some(_), Some('\'')) => i + 3,
        _ => i + 1,
    }
}

/// A Rust literal behind a prefix that the lexer first read as a name: `r"..."`, `r#"..."#`, `br"..."`,
/// `cr"..."`, `b"..."`, `c"..."` and `b'x'`. `None` when the name is just a name (a raw identifier
/// such as `r#type` included).
pub(crate) fn rust_prefixed_literal(chars: &[char], after: usize, prefix: &str) -> Option<usize> {
    let next = chars.get(after).copied();
    match prefix {
        "r" | "br" | "cr" => {
            let hashes = chars[after..].iter().take_while(|&&c| c == '#').count();
            if chars.get(after + hashes) != Some(&'"') {
                return None;
            }
            let mut j = after + hashes + 1;
            while j < chars.len() {
                if chars[j] == '"' && chars[j + 1..].iter().take(hashes).filter(|&&c| c == '#').count() == hashes {
                    return Some(j + 1 + hashes);
                }
                j += 1;
            }
            Some(chars.len())
        }
        "b" | "c" if next == Some('"') => Some(escaped_end(chars, after + 1, '"')),
        "b" if next == Some('\'') => Some(char_or_lifetime_end(chars, after)),
        _ => None,
    }
}

/// A C# string behind its `@` or `$` prefixes, or `None` when the prefix is something else (`@class`,
/// a verbatim identifier).
fn cs_prefixed_string_end(chars: &[char], i: usize) -> Option<usize> {
    let prefix = chars[i..].iter().take_while(|&&c| c == '@' || c == '$').count();
    if chars.get(i + prefix) != Some(&'"') {
        return None;
    }
    let letters = &chars[i..i + prefix];
    Some(cs_string_end(chars, i + prefix, letters.contains(&'@'), letters.contains(&'$')))
}

/// The end of a C# string whose opening quote is at `i`: a raw one (three quotes or more) closes on
/// the same run of quotes, a verbatim one doubles its quotes instead of escaping them, and an
/// interpolated one has holes, each skipped whole with whatever quotes it holds.
fn cs_string_end(chars: &[char], i: usize, verbatim: bool, interpolated: bool) -> usize {
    let quotes = chars[i..].iter().take_while(|&&c| c == '"').count();
    if quotes >= 3 {
        let mut j = i + quotes;
        while j < chars.len() {
            if chars[j..].iter().take_while(|&&c| c == '"').count() >= quotes {
                return j + quotes;
            }
            j += 1;
        }
        return chars.len();
    }
    let mut j = i + 1;
    while j < chars.len() {
        match (chars[j], chars.get(j + 1).copied()) {
            ('"', Some('"')) if verbatim => j += 2,
            ('"', _) => return j + 1,
            ('\\', _) if !verbatim => j += 2,
            ('{', Some('{')) | ('}', Some('}')) if interpolated => j += 2,
            ('{', _) if interpolated => j = cs_hole_end(chars, j + 1),
            _ => j += 1,
        }
    }
    chars.len()
}

/// The end of an interpolation hole that opened just before `from`: braces counted, and strings and
/// characters inside it skipped whole, so their quotes and braces do not count.
fn cs_hole_end(chars: &[char], from: usize) -> usize {
    let mut depth = 1usize;
    let mut j = from;
    while j < chars.len() {
        if let Some(end) = skipped_at(chars, j, true) {
            j = end;
            continue;
        }
        match chars[j] {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return j + 1;
                }
            }
            _ => {}
        }
        j += 1;
    }
    chars.len()
}
