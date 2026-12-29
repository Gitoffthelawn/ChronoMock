//! Ctrl+C in a session with Windows services (ADR-40).
//!
//! Without this it ends the core and the driver on the spot, and the services are put back by the guard,
//! where nobody sees how that went. With it the first Ctrl+C is the end of the session, in order and in
//! view, and a second one is the usual one.
//!
//! Every process on a console hears of it, so the core and the driver each have this for themselves. It is
//! not handed on to the programs a process starts: the target hears of Ctrl+C as it always does.

use std::sync::atomic::{AtomicU32, Ordering};

use windows::core::BOOL;
use windows::Win32::System::Console::{SetConsoleCtrlHandler, CTRL_BREAK_EVENT, CTRL_C_EVENT};

/// How often it was pressed.
static PRESSED: AtomicU32 = AtomicU32::new(0);

/// From here on the first Ctrl+C only asks for the end of the session.
pub(crate) fn asks_for_the_end() {
    // SAFETY: the handler is a function of this program, there for as long as the process is.
    if let Err(e) = unsafe { SetConsoleCtrlHandler(Some(on_event), true) } {
        crate::output::diag!("chrono: Ctrl+C will stop this program at once, and the services are then put back in the background ({e})");
    }
}

/// Whether the end was asked for.
pub(crate) fn asked() -> bool {
    PRESSED.load(Ordering::Relaxed) > 0
}

unsafe extern "system" fn on_event(event: u32) -> BOOL {
    BOOL::from(taken(event, &PRESSED))
}

/// Whether the event is dealt with here. What is not goes on to what Windows does by itself, which is to end
/// the process.
fn taken(event: u32, pressed: &AtomicU32) -> bool {
    matches!(event, CTRL_C_EVENT | CTRL_BREAK_EVENT) && pressed.fetch_add(1, Ordering::Relaxed) == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Console::{CTRL_CLOSE_EVENT, CTRL_LOGOFF_EVENT};

    #[test]
    fn the_first_press_asks_and_the_second_ends() {
        let pressed = AtomicU32::new(0);
        for closing in [CTRL_CLOSE_EVENT, CTRL_LOGOFF_EVENT] {
            assert!(!taken(closing, &pressed), "a console that closes takes the process with it");
        }
        assert!(taken(CTRL_C_EVENT, &pressed));
        assert!(!taken(CTRL_C_EVENT, &pressed) && !taken(CTRL_BREAK_EVENT, &pressed));
    }
}
