//! `--commands`: the session steered from this command's standard input, one protocol command per line
//! (docs/08 section 9).
//!
//! The commands are the core's (docs/08 section 5), and so are the answers: the core acks a command,
//! refuses it and reports the clock after it exactly as it does for the window, under the caller's own
//! id. This side reads the lines, hands on the ones that are commands, answers the ones that are not,
//! and closes the core's input when its own input ends. The core ends a session whose input closed
//! (docs/08 section 7), so a caller that stops, a test that crashed included, does not leave the
//! application on the session's clock.

use std::io::{BufRead, Write};

use chrono_proto::Event;

use super::write_command;
use crate::events::error_event;
use crate::output::{diag, outln};
use crate::wire::{read_line_bytes, LineRead};

/// The `origin` of an answer this side gives itself: a line it refused before any core saw it.
const ORIGIN: &str = "driver";

/// Hand the commands on this command's standard input to the core until that input ends, then close the
/// core's input - on a thread of its own, the only writer to the core's input from here on, so the loop
/// that reads the core never waits on a write and its idle limit keeps holding.
///
/// Nobody joins the thread. It waits on the caller's input, which is the caller's to end, and the driver
/// leaves once the session has ended whether or not the caller is still writing.
pub(super) fn forward_from_stdin(core: std::process::ChildStdin) {
    std::thread::spawn(move || {
        if let Err(e) = forward(std::io::stdin().lock(), core, |event| outln!("{}", event.to_ndjson())) {
            diag!("chrono: cannot read the commands on standard input ({e}), so the session ends here");
        }
    });
}

/// What one line of the caller's input is.
enum Line {
    /// A command, to hand on.
    Command(Box<chrono_proto::Command>),
    /// Nothing but blanks: no command, and nothing to answer.
    Blank,
    /// Not a command: the key it is refused under, and the id the line names when it names one, so a
    /// caller waiting on that id hears the refusal.
    Refused(Option<u64>, &'static str),
}

/// Read one line of the caller's input. The keys are the ones the core refuses the same mistakes with
/// on its own input, so a caller learns one set: a line past `MAX_PROTOCOL_LINE`, bytes that are not
/// UTF-8, and text that is not a command.
fn read_line(read: &LineRead, raw: &[u8]) -> Line {
    if *read == LineRead::TooLong {
        return Line::Refused(None, "protocol.line_too_long");
    }
    let Ok(text) = std::str::from_utf8(raw) else {
        return Line::Refused(None, "protocol.stream_unreadable");
    };
    let line = text.trim_end_matches(['\n', '\r']);
    if line.trim().is_empty() {
        return Line::Blank;
    }
    match chrono_proto::parse_command(line) {
        Ok(command) => Line::Command(Box::new(command)),
        Err(_) => Line::Refused(named_id(line), "protocol.bad_command_ignored"),
    }
}

/// The id a line that is not a command still names: a JSON object with a whole number at `id`.
fn named_id(line: &str) -> Option<u64> {
    serde_json::from_str::<serde_json::Value>(line).ok()?.get("id")?.as_u64()
}

/// The forwarding itself, with both ends handed in so a test can drive it: every command on `input` to
/// `core` as one line, and every refusal to `answer`, until `input` ends - and `core` is dropped then,
/// which closes the core's input. A line it cannot use is refused and the next one read whole, so one
/// bad line costs the caller that line and not the session. Stops early when the core's input is gone,
/// since nothing written after that reaches a session. A read of `input` that fails ends the session as
/// the end of the input does, and is answered first, as the core answers a failed read of its own input,
/// so a caller reading the events learns why the session ended. The error is handed back for its words.
fn forward(mut input: impl BufRead, mut core: impl Write, answer: impl Fn(&Event)) -> std::io::Result<()> {
    let mut raw = Vec::new();
    loop {
        let read = match read_line_bytes(&mut input, &mut raw) {
            Ok(LineRead::Eof) => return Ok(()),
            Ok(read) => read,
            Err(e) => {
                answer(&error_event(None, 1, "protocol.stream_unreadable", ORIGIN));
                return Err(e);
            }
        };
        match read_line(&read, &raw) {
            Line::Blank => {}
            Line::Refused(id, key) => answer(&error_event(id, 1, key, ORIGIN)),
            Line::Command(command) => {
                if write_command(&mut core, &command).is_err() {
                    return Ok(());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono_proto::Command;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    /// The core's input as a test holds it: what was written, and whether it was closed.
    #[derive(Clone, Default)]
    struct CoreInput {
        written: Rc<RefCell<Vec<u8>>>,
        closed: Rc<Cell<bool>>,
        writes: Rc<Cell<u32>>,
        broken: bool,
    }

    impl Write for CoreInput {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.writes.set(self.writes.get() + 1);
            if self.broken {
                return Err(std::io::ErrorKind::BrokenPipe.into());
            }
            self.written.borrow_mut().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Drop for CoreInput {
        fn drop(&mut self) {
            self.closed.set(true);
        }
    }

    /// What reached the core, as commands, one per line.
    fn commands(core: &CoreInput) -> Vec<Command> {
        let text = String::from_utf8(core.written.borrow().clone()).expect("the core is given text");
        assert!(text.is_empty() || text.ends_with('\n'), "every line handed on ends with its newline: {text:?}");
        text.lines().map(|l| chrono_proto::parse_command(l).expect("the core is given commands")).collect()
    }

    /// Run the forwarder over `input`, and give back the core's input as it was left, and the refusals
    /// as `(id, key, origin)`.
    fn forwarded(input: &[u8]) -> (CoreInput, Vec<(Option<u64>, String, String)>) {
        let core = CoreInput::default();
        let refused = RefCell::new(Vec::new());
        forward(std::io::Cursor::new(input.to_vec()), core.clone(), |event| match event {
            Event::Error { id, key, origin, .. } => refused.borrow_mut().push((*id, key.clone(), origin.clone())),
            other => panic!("the forwarder answered with {other:?}"),
        })
        .expect("a reader over memory does not fail");
        (core, refused.into_inner())
    }

    fn query(id: u64) -> String {
        format!("{{\"v\":1,\"type\":\"query\",\"id\":{id},\"what\":\"state\"}}\n")
    }

    /// Commands reach the core in the order written, each one line and nothing more - the caller's own
    /// `end` among them - and the end of the input closes the core's input, which ends the session.
    #[test]
    fn commands_reach_the_core_in_order_and_the_end_of_the_input_closes_the_core_s() {
        let input = format!(
            "{}{{\"v\":1,\"type\":\"set_multiplier\",\"id\":8,\"multiplier\":1440}}\r\n{}{}",
            query(7),
            query(9),
            "{\"v\":1,\"type\":\"end\",\"id\":10}"
        );
        let (core, refused) = forwarded(input.as_bytes());
        assert!(refused.is_empty(), "{refused:?}");
        let sent = commands(&core);
        let ids: Vec<u64> = sent.iter().map(crate::events::command_id).collect();
        assert_eq!(ids, [7, 8, 9, 10]);
        assert!(matches!(sent[1], Command::SetMultiplier { multiplier: 1440, .. }));
        assert!(matches!(sent[3], Command::End { .. }));
        assert!(core.closed.get(), "the end of the input left the core's input open");
    }

    /// Every way a line can fail to be a command is refused under the core's key for it, with the id
    /// the line names when it names one, and the line after it is read and handed on whole. A blank
    /// line is neither handed on nor refused.
    #[test]
    fn a_line_that_is_not_a_command_is_refused_and_the_next_one_still_goes() {
        let mut input = Vec::new();
        input.extend_from_slice(b"{\"v\":1,\"type\":\"jump\",\"id\":5}\n");
        input.extend_from_slice(b"{\"v\":1,\"type\":\"warp\",\"id\":-3}\n");
        input.extend_from_slice(b"not json\n");
        input.extend_from_slice(b"\n  \r\n");
        input.extend_from_slice(b"{\"id\":6,\"type\":\"query\",\"what\":\"st\xC3\x28te\"}\n");
        input.extend(vec![b'x'; crate::wire::MAX_PROTOCOL_LINE + 5]);
        input.extend_from_slice(b"\n");
        input.extend_from_slice(query(12).as_bytes());
        let (core, refused) = forwarded(&input);
        let driver = |id, key: &str| (id, key.to_string(), ORIGIN.to_string());
        assert_eq!(
            refused,
            [
                driver(Some(5), "protocol.bad_command_ignored"),
                driver(None, "protocol.bad_command_ignored"),
                driver(None, "protocol.bad_command_ignored"),
                driver(None, "protocol.stream_unreadable"),
                driver(None, "protocol.line_too_long"),
            ]
        );
        let ids: Vec<u64> = commands(&core).iter().map(crate::events::command_id).collect();
        assert_eq!(ids, [12], "the good line after the bad ones");
    }

    /// Once the core's input is gone nothing more is written, and the forwarder stops rather than
    /// reading the caller's input for nobody.
    #[test]
    fn a_core_that_is_gone_stops_the_forwarding() {
        let mut core = CoreInput::default();
        core.broken = true;
        let input = format!("{}{}", query(1), query(2));
        forward(std::io::Cursor::new(input.into_bytes()), core.clone(), |_| panic!("nothing to refuse"))
            .expect("a reader over memory does not fail");
        assert_eq!(core.writes.get(), 1, "one write failed and none followed it");
    }

    /// A read of the caller's input that fails ends the session like the end of the input - the core's
    /// input is closed - but not in silence: the events say the input could not be read, under the key
    /// the core uses for its own, and the failure goes back to the caller of `forward`, which says its
    /// words on standard error.
    #[test]
    fn an_input_that_cannot_be_read_ends_the_session_and_says_why() {
        struct Broken;
        impl std::io::Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("the handle is gone"))
            }
        }
        let core = CoreInput::default();
        let answered = RefCell::new(Vec::new());
        let err = forward(std::io::BufReader::new(Broken), core.clone(), |event| match event {
            Event::Error { id, key, origin, .. } => answered.borrow_mut().push((*id, key.clone(), origin.clone())),
            other => panic!("the forwarder answered with {other:?}"),
        })
        .expect_err("the failed read is handed back");
        assert_eq!(
            answered.into_inner(),
            [(None, "protocol.stream_unreadable".to_string(), ORIGIN.to_string())],
            "the events must say why the session ended"
        );
        assert!(err.to_string().contains("the handle is gone"), "{err}");
        assert!(core.closed.get(), "a failed read left the core's input open");
    }
}
