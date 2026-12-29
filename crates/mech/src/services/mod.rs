//! Windows services in a session (ADR-40): started by Windows and not by the core, so taken in by stopping
//! them, asking Windows to start them again and joining each before its first instruction.
//!
//! - `plan` - which services go in together and in what order, worked out before anything is touched.
//! - `catch` - a service started by Windows, with the hook in it before its program runs.
//! - `in_session` - the services of one session: taken in, watched while it runs, and given back.
//! - `library` - the copy of the hook that services load, which only administrators can change.
//! - `scm` - the service manager of Windows: what the services are, stopping one and starting it again.
//! - `turn` - the services of a plan taken in and given back, with the way back when a step fails.

mod catch;
mod in_session;
mod library;
mod plan;
mod scm;
mod turn;

pub use crate::lock::ServiceGuardLock;
pub use catch::OnClock;
pub use in_session::{of_services_alone, put_back, Change, NotIn, ServicesInSession};
pub use plan::{Barred, Installed, LeftOut, Member, NoPlan, Plan, Service, State, Why};
pub use scm::{Manager, NotDone};
pub use turn::{NotBack, NotTaken, Step, WhyNotBack};
