//! The quoting of a command line, so that a program reads its arguments back as they were given.

/// Quote one argument so the target's CRT (CommandLineToArgvW) parses it back verbatim, per the
/// standard Windows rule: double-quote when the argument is empty or holds whitespace or a quote,
/// and double the run of backslashes that precedes a quote or the closing quote. Without this an
/// `--args` value containing a space or quote would reach the target split or mangled (P9).
pub(crate) fn quote_arg(arg: &str) -> String {
    let needs_quotes = arg.is_empty()
        || arg
            .chars()
            .any(|c| c == ' ' || c == '\t' || c == '\n' || c == '\x0b' || c == '"');
    if !needs_quotes {
        return arg.to_string();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for c in arg.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                // Backslashes before a quote must be doubled to stay literal, then escape the quote.
                for _ in 0..(backslashes * 2 + 1) {
                    out.push('\\');
                }
                out.push('"');
                backslashes = 0;
            }
            _ => {
                for _ in 0..backslashes {
                    out.push('\\');
                }
                backslashes = 0;
                out.push(c);
            }
        }
    }
    // Trailing backslashes precede the closing quote, so double them too.
    for _ in 0..(backslashes * 2) {
        out.push('\\');
    }
    out.push('"');
    out
}

/// Quote a target path for the command line. Reuses `quote_arg` - one escaping rule for the whole
/// line, not two - but ALWAYS ends up wrapped: `CreateProcessW` resolves an unquoted path containing
/// spaces ambiguously, so the quotes are not optional here even when the escaping is a no-op.
pub(crate) fn quote_path(path: &str) -> String {
    let quoted = quote_arg(path);
    if quoted.starts_with('"') {
        return quoted; // already wrapped and escaped
    }

    // quote_arg leaves a token with no space or quote bare, so the wrapping is ours to add - and a
    // trailing backslash would then escape the closing quote (`"C:\dir\"` reads as a path plus an
    // unterminated quote). Double that run, the same rule quote_arg applies inside a wrapped argument.
    let trailing = quoted.chars().rev().take_while(|&c| c == '\\').count();
    let mut out = String::with_capacity(quoted.len() + trailing + 2);
    out.push('"');
    out.push_str(&quoted);
    for _ in 0..trailing {
        out.push('\\');
    }

    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quote_arg_leaves_simple_tokens_bare() {
        assert_eq!(quote_arg("simple"), "simple");
        assert_eq!(quote_arg("C:\\path\\file"), "C:\\path\\file"); // backslashes without a quote stay
        assert_eq!(quote_arg("a-b_c.txt"), "a-b_c.txt");
    }

    #[test]
    fn quote_arg_wraps_and_escapes() {
        assert_eq!(quote_arg("a b"), "\"a b\"");
        assert_eq!(quote_arg(""), "\"\"");
        assert_eq!(quote_arg("a\"b"), "\"a\\\"b\""); // an embedded quote is escaped
        // A trailing backslash is doubled before the closing quote so it stays literal.
        assert_eq!(quote_arg("with space\\"), "\"with space\\\\\"");
    }

    /// S-36. The path was wrapped in bare quotes, so one inside it ended the quoted section early and
    /// split the command line somewhere the caller never meant. Windows forbids a quote in a file name,
    /// so this is defence - but the path now goes through the same escaping as every argument, and an
    /// ordinary path still comes out exactly as the bare wrapping produced it.
    #[test]
    fn a_quote_in_the_target_path_cannot_break_the_command_line() {
        assert_eq!(quote_path("C:\\dir\\app.exe"), "\"C:\\dir\\app.exe\"");
        assert_eq!(quote_path("C:\\my apps\\app.exe"), "\"C:\\my apps\\app.exe\"");
        // The quote is escaped rather than closing the wrapper.
        assert_eq!(quote_path("C:\\od\"d\\app.exe"), "\"C:\\od\\\"d\\app.exe\"");
        // A trailing backslash is doubled so it cannot escape the closing quote.
        assert_eq!(quote_path("C:\\dir\\"), "\"C:\\dir\\\\\"");
    }
}
