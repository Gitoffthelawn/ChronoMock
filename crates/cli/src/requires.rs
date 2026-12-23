//! What a PowerShell script asks for in its `#requires` lines, read without starting PowerShell.
//!
//! PowerShell reads such a line wherever a comment can start, also behind a command, and nowhere else:
//! not inside the help of a script, which often quotes one, and not in text. So the script is walked the
//! way PowerShell walks it, past its comments and its text. The test asks PowerShell's own parser about
//! random scripts, and that is what settled each rule here (measured 2026-12-22 and 2026-12-23 on 5.1).
//!
//! One place is left out, because PowerShell has rules of its own there: a comment that touches the argument
//! of a command, as in `Get-Item $path<# this one #>`. Behind a variable or a number it is read as a comment
//! here, whatever stands before them.
//!
//! A wrong answer starts the script in the other PowerShell. One that needs 7 is then refused by 5.1 in
//! PowerShell's own words. One that does not would run in 7 with nothing to say so, which is why text
//! that only quotes the statement is told apart here.

/// What the character before the walk belongs to, which says whether a comment can open here.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Behind {
    /// Nothing: a blank, a separator, a comment or a text that ended.
    Nothing,
    /// A word such as a command or a path, where `#` and `<#` are characters like any other.
    Word,
    /// A variable, a number or a type, which a comment can stand right behind.
    Value,
}

impl Behind {
    /// What `c` leaves behind it, read after this.
    fn then(self, c: char) -> Behind {
        match self {
            _ if c.is_whitespace() || ";,|&(){}".contains(c) => Behind::Nothing,
            Behind::Value if c == '=' => Behind::Nothing,
            Behind::Nothing if c.is_ascii_digit() || "$@[+!".contains(c) => Behind::Value,
            Behind::Nothing => Behind::Word,
            same => same,
        }
    }
}

/// Whether the script asks for a PowerShell past 5.1: a version from 6 on, or the Core edition.
pub(crate) fn asks_for_seven(script: &str) -> bool {
    // Most scripts hold no such line, and the walk below is slow over the megabytes some carry inside.
    if !script.split('#').skip(1).any(|behind| behind.get(..8).is_some_and(|word| word.eq_ignore_ascii_case("requires"))) {
        return false;
    }
    let mut rest = script;
    let mut behind = Behind::Nothing;
    while let Some(c) = rest.chars().next() {
        if let Some(comment) = rest.strip_prefix("<#").filter(|_| behind != Behind::Word) {
            rest = past(comment, "#>");
            behind = Behind::Nothing;
        } else if c == '#' && behind != Behind::Word {
            let line = rest.split(['\r', '\n']).next().unwrap_or_default();
            if requirements(line).is_some_and(names_seven) {
                return true;
            }
            rest = &rest[line.len()..];
        } else if let Some(after) = past_text(rest) {
            // Text that opened a word of its own is one whole, so a `#` right behind it is a comment.
            rest = after;
        } else if let Some(after) = past_escaped(rest) {
            rest = after;
            behind = Behind::Word;
        } else {
            rest = &rest[c.len_utf8()..];
            behind = behind.then(c);
        }
    }
    false
}

/// What stands behind an escaped character, which PowerShell takes for itself, a quote among them.
fn past_escaped(script: &str) -> Option<&str> {
    let mut chars = script.strip_prefix('`')?.chars();
    chars.next();
    Some(chars.as_str())
}

/// What stands behind the first `mark`, or nothing when it never comes.
fn past<'a>(text: &'a str, mark: &str) -> &'a str {
    text.split_once(mark).map_or("", |(_, after)| after)
}

/// The two kinds of quote. PowerShell takes the curly ones for the straight ones, whichever way they curl.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Quote {
    Single,
    Double,
}

fn quote(c: char) -> Option<Quote> {
    match c {
        '\'' | '\u{2018}'..='\u{201b}' => Some(Quote::Single),
        '"' | '\u{201c}'..='\u{201e}' => Some(Quote::Double),
        _ => None,
    }
}

/// What stands behind the text that starts here, or `None` when none does. A doubled quote inside text
/// reads as two texts side by side, which ends in the same place.
fn past_text(script: &str) -> Option<&str> {
    let mut chars = script.chars();
    let first = chars.next()?;
    if first == '@' {
        return past_here_string(chars.as_str());
    }
    let opened = quote(first)?;
    while let Some(c) = chars.next() {
        if c == '`' && opened == Quote::Double {
            chars.next();
        } else if quote(c) == Some(opened) {
            break;
        }
    }
    Some(chars.as_str())
}

/// The same for a here-string, from the quote behind its `@`: it opens at the end of a line, and ends
/// where a line starts with the quote and an `@`.
fn past_here_string(script: &str) -> Option<&str> {
    let mut chars = script.chars();
    let opened = quote(chars.next()?)?;
    let mut rest = chars.as_str().trim_start_matches([' ', '\t']);
    if !rest.starts_with(['\r', '\n']) {
        return None;
    }
    while let Some(end) = rest.find(['\r', '\n']) {
        rest = &rest[end + 1..];
        let mut line = rest.chars();
        if line.next().and_then(quote) == Some(opened) && line.next() == Some('@') {
            return Some(line.as_str());
        }
    }
    Some("")
}

/// What follows `#requires` on a line that starts with it.
fn requirements(line: &str) -> Option<&str> {
    const WORD: &str = "#requires";
    let (word, rest) = line.split_at_checked(WORD.len())?;
    (word.eq_ignore_ascii_case(WORD) && rest.starts_with(char::is_whitespace)).then_some(rest)
}

/// The words of the statement, up to where it ends: at a `;` or another mark that ends a command, or at a
/// comment. A value may stand behind a colon as well as behind a blank.
fn words(statement: &str) -> Vec<&str> {
    let mut words = Vec::new();
    let mut rest = statement;
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == ':');
        let word = &rest[..word_length(rest)];
        if word.is_empty() || word.starts_with('#') {
            return words;
        }
        words.push(word);
        rest = &rest[word.len()..];
    }
}

/// How long the word at the start is. Text in quotes is a part of it whatever it holds, and so is what
/// stands between brackets, where a module is named with its version: `@{ModuleName='a';ModuleVersion='1.0'}`.
fn word_length(text: &str) -> usize {
    let mut rest = text;
    let mut open = 0u32;
    while let Some(c) = rest.chars().next() {
        match c {
            '(' | '{' => open += 1,
            ')' | '}' if open > 0 => open -= 1,
            _ if open == 0 && (c.is_whitespace() || ":;|)}".contains(c)) => break,
            _ => {}
        }
        rest = past_text(rest).unwrap_or(&rest[c.len_utf8()..]);
    }
    text.len() - rest.len()
}

fn names_seven(requirements: &str) -> bool {
    words(requirements).windows(2).any(|pair| {
        let value = pair[1].trim_matches(|c| quote(c).is_some());
        if names_parameter(pair[0], "Version", 1) {
            value.split('.').next().and_then(|major| major.parse::<u32>().ok()).is_some_and(|major| major >= 6)
        } else {
            names_parameter(pair[0], "PSEdition", 3) && value.eq_ignore_ascii_case("Core")
        }
    })
}

/// Whether `word` is a dash and `parameter`, or a beginning of it at least `least` letters long:
/// PowerShell takes a shortened name here as it does everywhere, and the shortest is the one that names
/// no other parameter. It takes the longer dashes for a hyphen, which a line copied from a page brings.
fn names_parameter(word: &str, parameter: &str, least: usize) -> bool {
    word.strip_prefix(['-', '\u{2013}', '\u{2014}', '\u{2015}'])
        .filter(|name| name.len() >= least)
        .and_then(|name| parameter.get(..name.len()).filter(|start| start.eq_ignore_ascii_case(name)))
        .is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_script_asks_for_powershell_7_in_its_requires_line() {
        for yes in [
            "#requires -Version 7",
            "#Requires -version 7.4",
            "  #REQUIRES -Modules Az -Version 6.0",
            "#requires -PSEdition Core",
            "param($x)\n'text'\n#requires -Version 7.0",
            "<# help #>\n#requires -Version 7",
            "<#\n#requires -Version 5\n#>\n#requires -Version 7",
            "#requires -Ver 7",
            "#requires -Version:7",
            "Get-Date #requires -Version 7",
            "$mark = '<#'\r#requires -Version 7",
            "#requires -Version 7;",
            "#requires -PSEdition Core; Get-Date",
            "#requires -Modules @{ ModuleName = 'Az'; ModuleVersion = '1.0' } -Version 7",
            "Write-Output C:\\a<#\n#requires -Version 7",
        ] {
            assert!(asks_for_seven(yes), "{yes}");
        }
        for no in [
            "",
            "#requires -Version 5.1",
            "#requires -PSEdition Desktop",
            "#requires -RunAsAdministrator",
            "#requires",
            "#requiresx -Version 7",
            "# requires -Version 7",
            "'#requires' # -Version 7",
            "<#\n.NOTES\n#requires -Version 7\n#>\nGet-Date",
            "Get-Date <# a comment\n#requires -Version 7\n#>",
            "#requires -Version 5.1 # and not -Version 7",
            "$text = @'\n#requires -Version 7\n'@",
            "#requires -Version 5.1; -Version 7",
            "#requires -Modules 'x -Version 7'",
            "$x<#\n#requires -Version 7\n#>",
        ] {
            assert!(!asks_for_seven(no), "{no}");
        }
    }

    mod properties {
        use super::*;
        use chrono_mech::PowerShell;
        use proptest::prelude::*;
        use proptest::sample::select;
        use proptest::strategy::ValueTree;
        use proptest::test_runner::TestRunner;
        use std::path::PathBuf;
        use std::process::Command;

        /// What a script is written from: the statement in the forms PowerShell takes and in ones that
        /// only look like it, comments that open, close and open again, and text that holds the marks of
        /// either.
        const PIECES: &[&str] = &[
            "#requires -Version 7", "#Requires -version 5.1", "  #requires -Version 6.0", "\t#REQUIRES -Version 7.4",
            "\u{a0}#requires -Version 7", "#requires -PSEdition Core", "#requires -PSEdition Desktop",
            "#requires -Modules Microsoft.PowerShell.Utility -Version 7.2", "#requires -Version '7.0'", "#requires -Version \"7\"",
            "#requires -Version:7", "#requires -Ver 7", "#requires -v 7", "#requires -PSEd Core", "#requires -PSE Core",
            "#requires \u{2013}Version 7", "#requires  -Version   7  ", "#requires -RunAsAdministrator", "#requires-Version 7",
            "# requires -Version 7", "##requires -Version 7", "zq#requires -Version 7", "Write-Output 1 #requires -Version 7",
            "Write-Output 1;", "$a = '<#'", "$a = \"#>\"", "$a = \"`\"<#\"", "$a = 'it''s <#'", "$a = \u{2018}<#\u{2019}", "`'", "<# help", "help #>",
            "#>", "<# x #>", "<# a #> <# b", "#> <# c", "<# d #> #requires -Version 7", "#> #requires -Version 7", "# <# no block",
            "'#requires -Version 7'", "", "$a = @'", "'@", "$a = @\"", "\"@", "$a = '", "'", "$a = \"", "\"",
            "#requires -Version 7;", "#requires -PSEdition Core; zq", "#requires -Version '7'; zq", "#requires -Version 5.1; -Version 7",
            "#requires -Modules 'x -Version 7'", "#requires -Modules 'x #' -Version 7", "#requires -Modules x;y -Version 7",
            "#requires -Modules @{ModuleName='x';ModuleVersion='1.0'} -Version 7", "zq<#", "zq<# x #>", "Write-Output C:\\zq<#", "`<#",
            "zq=#requires -Version 7",
            // At the start of a statement, for the reason the top of this file gives.
            ";$a<#", ";$a[0]<# x", ";1<# x #>", ";[int]<# x #>1", ";$a#requires -Version 7", ";$a=#requires -Version 7",
        ];

        fn script() -> impl Strategy<Value = String> {
            let piece = (select(PIECES), select(vec!["\n", "\n", "\r\n", "\r", " "]));
            proptest::collection::vec(piece, 0..7)
                .prop_map(|pieces| pieces.into_iter().map(|(piece, end)| format!("{piece}{end}")).collect())
        }

        /// Between two scripts in the file PowerShell reads. No piece above holds it.
        const BETWEEN: char = '\u{1e}';

        /// What Windows PowerShell's own parser says about each script: `7` for one that asks for a
        /// PowerShell past 5.1, `5` for one that does not, `-` for one it would not run at all.
        fn read_by_powershell(scripts: &[String]) -> Vec<char> {
            const JUDGE: &str = "$scripts = [IO.File]::ReadAllText($env:CHRONO_SCRIPTS).Split([char]0x1e)
                $said = foreach ($script in $scripts) {
                    $errors = $null
                    $asked = [Management.Automation.Language.Parser]::ParseInput($script, [ref]$null, [ref]$errors).ScriptRequirements
                    if ($errors) { '-' }
                    elseif ($asked -and ($asked.RequiredPSVersion.Major -ge 6 -or $asked.RequiredPSEditions -contains 'Core')) { '7' }
                    else { '5' }
                }
                [IO.File]::WriteAllText($env:CHRONO_SCRIPTS + '.said', -join $said)";
            let file = std::env::temp_dir().join(format!("chrono-requires-{}.txt", std::process::id()));
            let said = PathBuf::from(format!("{}.said", file.display()));
            std::fs::write(&file, scripts.join(&BETWEEN.to_string())).expect("the scripts, written");
            let program = chrono_mech::powershell_program(PowerShell::Windows).expect("Windows PowerShell");
            let out = Command::new(program)
                .args(["-NoProfile", "-NonInteractive", "-Command", JUDGE])
                .env("CHRONO_SCRIPTS", &file)
                .output()
                .expect("Windows PowerShell runs");
            let answers = std::fs::read_to_string(&said);
            let _ = std::fs::remove_file(&file);
            let _ = std::fs::remove_file(&said);
            answers.unwrap_or_else(|e| panic!("no answer ({e}): {}", String::from_utf8_lossy(&out.stderr))).chars().collect()
        }

        /// PowerShell itself is asked about as many scripts as a property here draws cases, in one process:
        /// a script asks for PowerShell 7 here exactly when PowerShell says it does.
        #[test]
        fn a_script_asks_for_powershell_7_exactly_when_powershell_says_so() {
            let mut runner = TestRunner::default();
            let scripts: Vec<String> = (0..runner.config().cases)
                .map(|_| script().new_tree(&mut runner).expect("a script").current())
                .collect();
            let answers = read_by_powershell(&scripts);
            assert_eq!(answers.len(), scripts.len(), "PowerShell answered for another number of scripts");
            for answer in ['5', '7', '-'] {
                assert!(answers.contains(&answer), "no script drawn was answered {answer:?}, so this asked too little");
            }
            let mut wrong: Vec<_> = scripts
                .iter()
                .zip(&answers)
                .filter(|(script, answer)| **answer != '-' && asks_for_seven(script) != (**answer == '7'))
                .collect();
            wrong.sort_by_key(|(script, _)| script.len());
            let few = &wrong[..wrong.len().min(8)];
            assert!(wrong.is_empty(), "PowerShell answers otherwise for {} scripts, the shortest: {few:#?}", wrong.len());
        }
    }
}
