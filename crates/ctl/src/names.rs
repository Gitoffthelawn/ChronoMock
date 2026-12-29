//! The names a session's shared objects stand under: its control block, the lock that keeps it the only
//! session, and the events its changes are announced on.
//!
//! 🔴 This is the ONE source of the names, and until 2026-09-06 it was not: a constant read like a
//! contract while the real name was a literal repeated in FOUR places across `chrono-hook` and
//! `chrono-mech`, so changing it changed nothing.

use crate::CHANGE_EVENTS;

/// How far a session reaches, which decides the namespace its objects are made in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    /// The programs of one signed-in user: the ordinary session, which needs no administrator.
    User,
    /// The whole machine: a session with a Windows service in it, or with a program of another account.
    /// A service lives in a Windows session of its own, where the names of a user's session mean nothing
    /// (MS Learn, "Kernel object namespaces"). Making a section here takes a privilege only administrators
    /// and services hold, so an ordinary program cannot put a block of its own in this place first.
    Machine,
}

/// The named objects of one session, each a NUL-terminated UTF-16 name.
pub struct SessionNames {
    /// The control block (`Ctl`).
    pub block: &'static [u16],
    /// The lock a core holds for as long as its session lives.
    pub lock: &'static [u16],
    /// The events that say the session changed speed or jumped (ADR-36).
    ///
    /// Every process of the session waits on them, and Windows has no event that wakes every waiter and is
    /// ready again by itself. So there are a few, taken in turn: change number `n` is announced on event
    /// `n % CHANGE_EVENTS`, which stands set until the turn comes back to it. A process that has seen change
    /// `n` waits for the event of `n + 1`, so one that was busy when it was set finds it set later. A
    /// wake-up is missed only by a process that `CHANGE_EVENTS` changes pass between its look and its wait,
    /// which is why nobody waits on these events for ever: the hook looks at the count again after a while.
    pub changes: [&'static [u16]; CHANGE_EVENTS],
}

/// One name in the namespace `$space`, as a `static`. A `const` would be inlined at every use, so a pointer
/// to one would point into a temporary. The `windows` crate's `w!` cannot serve: this crate has no
/// dependencies at all, which the layer guard enforces.
macro_rules! name {
    ($space:literal, $name:literal) => {{
        const TEXT: &str = concat!($space, "\\", $name);
        static WIDE: [u16; TEXT.len() + 1] = ascii_utf16_z(TEXT);
        &WIDE
    }};
}

macro_rules! names_in {
    ($space:literal) => {
        SessionNames {
            block: name!($space, "ChronoCtl"),
            lock: name!($space, "ChronoCtl.lock"),
            changes: [
                name!($space, "ChronoCtl.change0"),
                name!($space, "ChronoCtl.change1"),
                name!($space, "ChronoCtl.change2"),
                name!($space, "ChronoCtl.change3"),
            ],
        }
    };
}

static OF_A_USER: SessionNames = names_in!("Local");
static OF_THE_MACHINE: SessionNames = names_in!("Global");

/// The lock of the process that puts the Windows services of a session back, held from before the first one
/// is stopped until that process ends. Services are the machine's, so there is one.
pub static SERVICE_GUARD_LOCK: &[u16] = name!("Global", "ChronoCtl.guard");

impl Reach {
    /// Where a hook looks for the session its process belongs to, in this order. A block of an ended
    /// session can still stand under the first name, held by a program that session left running, so the
    /// hook goes by whether the core behind a block lives and not by the first name that answers.
    pub const ALL: [Reach; 2] = [Reach::User, Reach::Machine];

    /// The names of a session with this reach.
    pub fn names(self) -> &'static SessionNames {
        match self {
            Reach::User => &OF_A_USER,
            Reach::Machine => &OF_THE_MACHINE,
        }
    }
}

/// ASCII string to a NUL-terminated UTF-16 array, at compile time.
///
/// ASCII only, and it refuses anything else: these are fixed object names this crate owns, not
/// user input. `N` must be the length plus one for the terminator, and a mismatch is a COMPILE
/// error rather than a truncated object name - which would silently open a different section and
/// hand the target a clock nobody is driving.
const fn ascii_utf16_z<const N: usize>(s: &str) -> [u16; N] {
    let bytes = s.as_bytes();
    assert!(bytes.len() + 1 == N, "N must be the string length plus the NUL terminator");
    let mut out = [0u16; N];
    let mut i = 0;
    while i < bytes.len() {
        assert!(bytes[i] < 128, "ascii_utf16_z takes ASCII only");
        out[i] = bytes[i] as u16;
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(name: &[u16]) -> String {
        let (&zero, letters) = name.split_last().expect("a name");
        assert_eq!(zero, 0, "a name ends in a zero");
        String::from_utf16(letters).expect("a name is text")
    }

    fn all_of(names: &SessionNames) -> Vec<String> {
        [names.block, names.lock].into_iter().chain(names.changes).map(text).collect()
    }

    /// Each reach has six names of its own in its own namespace, and the two sets differ in nothing else:
    /// a hook that opened the block of one and the events of the other would never hear a jump.
    #[test]
    fn the_two_reaches_name_the_same_objects_in_two_namespaces() {
        let user = all_of(Reach::User.names());
        let machine = all_of(Reach::Machine.names());
        // Word for word: a wrong name opens a different object, which no other test here would notice.
        let events = (0..CHANGE_EVENTS).map(|n| format!("Local\\ChronoCtl.change{n}"));
        let expected: Vec<String> =
            ["Local\\ChronoCtl", "Local\\ChronoCtl.lock"].map(String::from).into_iter().chain(events).collect();
        assert_eq!(user, expected);
        for (of_user, of_machine) in user.iter().zip(&machine) {
            assert_eq!(of_user.strip_prefix("Local\\"), of_machine.strip_prefix("Global\\"));
            assert!(of_user.starts_with("Local\\") && of_machine.starts_with("Global\\"), "{of_user} {of_machine}");
        }
        let mut each_once = user.clone();
        each_once.sort();
        each_once.dedup();
        assert_eq!(each_once.len(), user.len(), "two objects share a name");
    }
}
