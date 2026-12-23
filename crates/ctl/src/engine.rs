//! What a session asks of a WebView2 engine the application starts, and how the asking is written on the
//! engine's command line (ADR-33).
//!
//! WebView2 starts its browser process from inside the application, and a session reaches the pages through
//! the debugging port that browser opens. The switch that opens it used to travel in the
//! `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` variable, and two kinds of application lost it there (measured
//! 2026-12-23): one that sets the variable itself, and one that starts its web console with an environment of
//! its own. The hook writes it on the command line instead, at the one moment the browser is started, and
//! nothing is left behind in a process that outlives the session.
//!
//! One browser serves every program that opens the same data folder, and WebView2 refuses the page to a
//! program whose switches differ from those the running browser was started with. So a browser that is
//! already there decides: a new line gets exactly the switches of a session that one carries, whatever
//! this session asks and after it has ended too ([`EngineAsk::to_write`]).
//!
//! Everything here is pure and allocates nothing: the hook reads it from a detour.

/// The browser process of WebView2, by the name its runtime gives it. The runtime's name, not any
/// application's: the evergreen runtime, a fixed version and the preview channels all carry it.
pub const WEBVIEW2_BROWSER: &str = "msedgewebview2.exe";

/// The switch that makes a Chromium open a DevTools port. Zero is an ephemeral port: the session finds
/// the number in the table of listening sockets, so it never needs to know it up front.
pub const DEBUGGING_PORT_SWITCH: &str = "--remote-debugging-port";
/// [`DEBUGGING_PORT_SWITCH`] as a session writes it.
pub const OPEN_ANY_PORT: &str = "--remote-debugging-port=0";
/// The other way to a DevTools endpoint. An engine told to use it keeps it, and gets no port beside it.
const DEBUGGING_PIPE_SWITCH: &str = "--remote-debugging-pipe";

/// The switches that stop a Chromium engine slowing the timers of a minimized, hidden or covered
/// window (R4-N28). Measured on Chromium 154 without Chrono Mock: a 16 ms timer in a minimized window
/// ran 11 to 15 times in ten seconds without them and 625 times with them - as often as in a visible
/// one. One list for the browser of a Chromium target and the engines inside an application.
pub const BACKGROUND_TIMER_SWITCHES: [&str; 3] = [
    "--disable-background-timer-throttling",
    "--disable-renderer-backgrounding",
    "--disable-backgrounding-occluded-windows",
];

/// The switch that names the data folder, which is what two programs share a browser by.
const DATA_FOLDER_SWITCH: &str = "--user-data-dir=";

const QUOTE: u16 = b'"' as u16;
const BACKSLASH: u16 = b'\\' as u16;

/// What the session asks of every WebView2 browser an application of its family starts. Nothing at all is
/// the default, and what `--no-embedded` leaves.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EngineAsk {
    /// Open a debugging port, so the session can reach the pages.
    pub open_port: bool,
    /// Keep the timers of hidden windows at speed.
    pub keep_timers: bool,
}

const ASK_OPEN_PORT: u32 = 1;
const ASK_KEEP_TIMERS: u32 = 2;

impl EngineAsk {
    /// The ask as the control block carries it.
    #[must_use]
    pub fn to_bits(self) -> u32 {
        (if self.open_port { ASK_OPEN_PORT } else { 0 }) | (if self.keep_timers { ASK_KEEP_TIMERS } else { 0 })
    }

    /// The ask read back from the control block. A bit nobody here wrote means nothing.
    #[must_use]
    pub fn from_bits(bits: u32) -> EngineAsk {
        EngineAsk { open_port: bits & ASK_OPEN_PORT != 0, keep_timers: bits & ASK_KEEP_TIMERS != 0 }
    }

    /// The switches to write on `line`, in order, each only when the line does not carry it yet: the ones
    /// asked for, or with a browser already running for the same data folder (`running`, its command line)
    /// the ones that browser carries. It may carry them from a session that has ended.
    ///
    /// A line that asks for a port or a pipe of its own keeps that choice: two port switches on one command
    /// line would leave it to the engine which one counts, and the session finds the application's port as well
    /// as one of its own. A line that ends inside quotes gets nothing: what is written after it would become
    /// part of the application's own last argument.
    pub fn to_write<'a>(self, line: &'a [u16], running: Option<&'a [u16]>) -> impl Iterator<Item = &'static str> + 'a {
        let takes_more = !ends_inside_quotes(line);
        let wanted = move |asked: bool, switch: &str| takes_more && running.map_or(asked, |running| carries(running, switch));
        let port = (wanted(self.open_port, OPEN_ANY_PORT) && !asks_for_debugging(line)).then_some(OPEN_ANY_PORT);
        let timers = BACKGROUND_TIMER_SWITCHES
            .into_iter()
            .filter(move |switch| wanted(self.keep_timers, switch) && !carries(line, switch));
        port.into_iter().chain(timers)
    }
}

/// Whether a command line asks for a DevTools endpoint, by port or by pipe.
#[must_use]
pub fn asks_for_debugging(line: &[u16]) -> bool {
    words(line).any(|word| starts_with(word, DEBUGGING_PORT_SWITCH) || starts_with(word, DEBUGGING_PIPE_SWITCH))
}

/// Whether a command line carries a switch a session writes. An application may ask for the same ones itself.
#[must_use]
pub fn carries_a_session_switch(line: &[u16]) -> bool {
    carries(line, OPEN_ANY_PORT) || BACKGROUND_TIMER_SWITCHES.iter().any(|switch| carries(line, switch))
}

/// Whether a process start is that of a WebView2 browser: its program is [`WEBVIEW2_BROWSER`], and its
/// line gives it no role. Every helper the browser starts later is the same program with a `--type=` of its
/// own, and a debugging switch means nothing to it.
///
/// `app` is the program as the caller named it, when it did, and otherwise the line says which it is.
#[must_use]
pub fn is_webview2_browser(app: Option<&[u16]>, line: &[u16]) -> bool {
    names_browser(app.unwrap_or_else(|| program_of(line))) && !words(line).any(|word| starts_with(word, "--type="))
}

/// The data folder a browser's command line names, without the quotes around it - the engine writes them
/// around the folder alone, and around the whole switch is the other way a switch is quoted.
#[must_use]
pub fn data_folder(line: &[u16]) -> Option<&[u16]> {
    let word = words(line).find(|word| starts_with(word, DATA_FOLDER_SWITCH))?;
    let value = &word[DATA_FOLDER_SWITCH.len()..];
    let folder = match value.split_first() {
        Some((&QUOTE, rest)) => up_to(rest, |c| c == QUOTE),
        _ => value,
    };
    (!folder.is_empty()).then_some(folder)
}

/// Whether two data folders are written the same, whatever the case of their ASCII letters and with or
/// without a separator at the end. Compared as text, because one library writes both of them.
#[must_use]
pub fn same_folder(a: &[u16], b: &[u16]) -> bool {
    let (a, b) = (without_last_separator(a), without_last_separator(b));
    a.len() == b.len() && a.iter().zip(b).all(|(&a, &b)| lower(a) == lower(b))
}

/// Whether the file a path ends in is the browser's, whatever the case.
#[must_use]
pub fn names_browser(path: &[u16]) -> bool {
    let file = path.rsplit(|&c| is_separator(c)).next().unwrap_or(path);
    file.len() == WEBVIEW2_BROWSER.len() && file.iter().zip(WEBVIEW2_BROWSER.bytes()).all(|(&c, b)| lower(c) == u16::from(b))
}

/// The program a command line starts, as far as it can be read without asking the disk: the text between
/// the quotes when the line opens with one, and the first word otherwise.
fn program_of(line: &[u16]) -> &[u16] {
    match line.split_first() {
        Some((&QUOTE, rest)) => up_to(rest, |c| c == QUOTE),
        _ => words(line).next().unwrap_or(&[]),
    }
}

/// The words of a command line, split where Windows splits them (`CommandLineToArgvW`), so a folder named
/// `my --type=x` inside quotes is no switch. A word quoted as a whole comes without its quotes, and quotes
/// inside a word stay in it.
fn words(line: &[u16]) -> impl Iterator<Item = &[u16]> {
    let mut rest = line;
    std::iter::from_fn(move || {
        let start = rest.iter().position(|&c| !is_space(c))?;
        let mut quoting = Quoting::default();
        let end = rest[start..].iter().position(|&c| quoting.splits_at(c)).map_or(rest.len(), |length| start + length);
        let word = &rest[start..end];
        rest = &rest[end..];
        Some(match word.split_first() {
            Some((&QUOTE, inside)) => inside.strip_suffix(&[QUOTE]).unwrap_or(inside),
            _ => word,
        })
    })
}

/// Whether what is written after a command line would stand inside its last quotes.
fn ends_inside_quotes(line: &[u16]) -> bool {
    let mut quoting = Quoting::default();
    line.iter().for_each(|&c| {
        quoting.splits_at(c);
    });
    quoting.open
}

/// Where a reader of a command line stands. A quote after an odd number of backslashes is a character of the
/// word and opens or closes nothing.
#[derive(Default)]
struct Quoting {
    open: bool,
    escaped: bool,
}

impl Quoting {
    /// Take the next character, and say whether it separates two words.
    fn splits_at(&mut self, c: u16) -> bool {
        if c == QUOTE && !self.escaped {
            self.open = !self.open;
        }
        self.escaped = c == BACKSLASH && !self.escaped;
        !self.open && is_space(c)
    }
}

/// Whether one of the words of a command line is exactly `switch`.
fn carries(line: &[u16], switch: &str) -> bool {
    words(line).any(|word| word.len() == switch.len() && starts_with(word, switch))
}

fn starts_with(word: &[u16], switch: &str) -> bool {
    word.len() >= switch.len() && word.iter().zip(switch.bytes()).all(|(&c, b)| c == u16::from(b))
}

fn up_to(text: &[u16], ends: impl Fn(u16) -> bool) -> &[u16] {
    text.split(|&c| ends(c)).next().unwrap_or(text)
}

fn without_last_separator(folder: &[u16]) -> &[u16] {
    match folder.split_last() {
        Some((&last, rest)) if is_separator(last) => rest,
        _ => folder,
    }
}

fn is_space(c: u16) -> bool {
    c == u16::from(b' ') || c == u16::from(b'\t')
}

fn is_separator(c: u16) -> bool {
    c == u16::from(b'\\') || c == u16::from(b'/')
}

fn lower(c: u16) -> u16 {
    u8::try_from(c).map_or(c, |c| u16::from(c.to_ascii_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    /// The line WebView2 159 starts its browser with, as measured (`tools/probes/pwebconsole`).
    const BROWSER: &str = r#""C:\Program Files (x86)\Microsoft\EdgeWebView\Application\159.0.4402.78\msedgewebview2.exe" --embedded-browser-webview=1 --webview-exe-name=app.exe --user-data-dir="C:\Data of mine\udf\EBWebView" --noerrdialogs --mojo-named-platform-channel-pipe=60892.79220.158 /pfhostedapp:58ca8b"#;

    const PORT: EngineAsk = EngineAsk { open_port: true, keep_timers: false };
    const BOTH: EngineAsk = EngineAsk { open_port: true, keep_timers: true };

    fn written(ask: EngineAsk, line: &str, running: Option<&str>) -> Vec<&'static str> {
        let running = running.map(wide);
        ask.to_write(&wide(line), running.as_deref()).collect()
    }

    #[test]
    fn the_browser_is_known_by_its_program_and_by_having_no_role() {
        assert!(is_webview2_browser(None, &wide(BROWSER)));
        assert!(is_webview2_browser(Some(&wide(r"D:\runtime\MSEdgeWebView2.EXE")), &wide("--anything")));
        assert!(is_webview2_browser(None, &wide("msedgewebview2.exe --user-data-dir=C:/x")));
        assert!(!is_webview2_browser(None, &wide(&format!("{BROWSER} --type=renderer"))), "a helper of the browser");
        assert!(!is_webview2_browser(None, &wide(r#""C:\apps\app.exe" msedgewebview2.exe"#)), "named as an argument only");
        assert!(!is_webview2_browser(Some(&wide(r"C:\apps\app.exe")), &wide(BROWSER)), "the program named is another");
        assert!(!is_webview2_browser(None, &wide(r"C:\my-msedgewebview2.exe")), "a longer name");
        assert!(!is_webview2_browser(None, &[]));
    }

    /// What stands inside the quotes of one argument is that argument's text, whatever it looks like.
    #[test]
    fn a_folder_named_like_a_switch_is_no_switch() {
        let odd = r#"msedgewebview2.exe --user-data-dir="C:\my --type=x --remote-debugging-port=1 --user-data-dir=D:\b" --y"#;
        assert!(is_webview2_browser(None, &wide(odd)), "a role read out of a folder's name");
        assert!(!asks_for_debugging(&wide(odd)));
        assert_eq!(written(PORT, odd, None), [OPEN_ANY_PORT]);
        let folder = data_folder(&wide(odd)).map(String::from_utf16_lossy);
        assert_eq!(folder.as_deref(), Some(r"C:\my --type=x --remote-debugging-port=1 --user-data-dir=D:\b"));
        // The canaries: the same switches as arguments of their own, quoted as a whole too.
        for (line, browser) in [(r#"msedgewebview2.exe "--type=gpu""#, false), (r#"msedgewebview2.exe "--remote-debugging-port=1""#, true)] {
            assert_eq!(is_webview2_browser(None, &wide(line)), browser, "{line}");
            assert_eq!(asks_for_debugging(&wide(line)), browser, "{line}");
        }
    }

    /// `\"` is a quote that belongs to the text, so a folder written with a separator before its closing quote
    /// leaves the quotes open to the end of the line. A switch put there would change the folder.
    #[test]
    fn a_line_that_ends_inside_quotes_is_left_as_it_is() {
        for open in [r#"msedgewebview2.exe --user-data-dir="C:\x\" --y"#, r#"msedgewebview2.exe "C:\x"#] {
            assert!(written(BOTH, open, None).is_empty(), "{open}");
        }
        let closed = r#"msedgewebview2.exe --user-data-dir="C:\x\\" --y"#;
        assert_eq!(written(PORT, closed, None), [OPEN_ANY_PORT], "two backslashes are one, and the quote closes");
    }

    #[test]
    fn a_browser_that_starts_afresh_gets_what_its_line_does_not_say() {
        assert_eq!(written(PORT, BROWSER, None), [OPEN_ANY_PORT]);
        assert_eq!(written(BOTH, BROWSER, None)[1..], BACKGROUND_TIMER_SWITCHES);
        assert!(written(EngineAsk::default(), BROWSER, None).is_empty(), "nothing asked, nothing written");
        // A port or a pipe the application or the tester chose stays the only one.
        for own in ["--remote-debugging-port=9222", "--remote-debugging-pipe"] {
            assert!(written(PORT, &format!("{BROWSER} {own}"), None).is_empty(), "{own}");
        }
        let one_already = format!("{BROWSER} {}", BACKGROUND_TIMER_SWITCHES[1]);
        assert_eq!(
            written(BOTH, &one_already, None),
            [OPEN_ANY_PORT, BACKGROUND_TIMER_SWITCHES[0], BACKGROUND_TIMER_SWITCHES[2]]
        );
    }

    /// The browser already running for the data folder decides. One started outside the session has no port,
    /// and a line that asked for one was refused by WebView2 (measured 2026-12-23, 0x8007139F). One the session
    /// started has it, and a line without it would be refused the same way.
    #[test]
    fn a_browser_already_running_decides_the_switches() {
        assert!(written(BOTH, BROWSER, Some(BROWSER)).is_empty(), "started outside the session");
        let ours = format!("{BROWSER} {OPEN_ANY_PORT}");
        assert_eq!(written(BOTH, BROWSER, Some(&ours)), [OPEN_ANY_PORT], "started by a session that kept no timers");
        assert_eq!(written(EngineAsk::default(), BROWSER, Some(&ours)), [OPEN_ANY_PORT], "opened after that session ended");
        let its_own_port = format!("{BROWSER} --remote-debugging-port=9222");
        assert!(written(PORT, BROWSER, Some(&its_own_port)).is_empty(), "another port is another switch");
        for (line, carries) in [(ours.as_str(), true), (its_own_port.as_str(), false), (BROWSER, false)] {
            assert_eq!(carries_a_session_switch(&wide(line)), carries, "{line}");
        }
    }

    #[test]
    fn the_data_folder_is_read_however_the_switch_is_quoted() {
        let folder = |line: &str| data_folder(&wide(line)).map(String::from_utf16_lossy);
        assert_eq!(folder(BROWSER).as_deref(), Some(r"C:\Data of mine\udf\EBWebView"));
        assert_eq!(folder(r#"x.exe "--user-data-dir=C:\a b" --y"#).as_deref(), Some(r"C:\a b"));
        assert_eq!(folder(r"x.exe --user-data-dir=C:\a --y").as_deref(), Some(r"C:\a"));
        assert_eq!(folder("x.exe --user-data-dir= --y"), None, "named and empty");
        assert_eq!(folder("x.exe --not--user-data-dir=C:/a"), None, "the end of another switch");
        assert_eq!(folder("x.exe"), None);

        let same = |a: &str, b: &str| same_folder(&wide(a), &wide(b));
        assert!(same(r"C:\Data\UDF", r"c:\data\udf\"));
        assert!(!same(r"C:\Data\UDF", r"C:\Data\UDF2"));
        assert!(!same(r"C:\Data\UDF", ""));
    }

    #[test]
    fn the_ask_survives_the_control_block() {
        for open_port in [false, true] {
            for keep_timers in [false, true] {
                let ask = EngineAsk { open_port, keep_timers };
                assert_eq!(EngineAsk::from_bits(ask.to_bits()), ask);
            }
        }
        assert_eq!(EngineAsk::default().to_bits(), 0, "a zeroed block asks nothing");
        assert_eq!(EngineAsk::from_bits(!3), EngineAsk::default(), "bits nobody wrote mean nothing");
    }

    /// Any text at all, with pieces of a real line in it more often than chance would put them there.
    fn any_line() -> impl Strategy<Value = Vec<u16>> {
        let piece = prop_oneof![
            Just(wide("msedgewebview2.exe")),
            Just(wide("--user-data-dir=")),
            Just(wide(OPEN_ANY_PORT)),
            Just(wide("--type=")),
            Just(wide("\"")),
            Just(wide(" ")),
            proptest::collection::vec(any::<u16>(), 0..6),
        ];
        proptest::collection::vec(piece, 0..12).prop_map(|pieces| pieces.concat())
    }

    proptest! {
        /// Whatever a program puts on a command line, reading it ends, and what a session writes on it is
        /// written once: a line that has been given its switches is asked for none again.
        #[test]
        fn a_line_given_its_switches_is_given_none_again(line in any_line(), running in proptest::option::of(any_line())) {
            let _ = (is_webview2_browser(None, &line), data_folder(&line));
            let mut given = line.clone();
            for switch in BOTH.to_write(&line, running.as_deref()) {
                given.push(u16::from(b' '));
                given.extend(switch.encode_utf16());
            }
            prop_assert!(given.starts_with(&line), "the program's own line is not touched");
            prop_assert_eq!(BOTH.to_write(&given, running.as_deref()).count(), 0);
        }
    }
}
