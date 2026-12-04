//! Lazy Print's state machine: what the window shows and does, as a core that takes events and gives a snapshot.
//!
//! The core does no I/O. Whatever needs the system (reading queues and printer capabilities, opening files, sending a
//! pass to a printer, keeping settings, the clock) is an `Effect` the platform performs; what comes back is an `Event`.
//! The window's actions are methods on `Core`. After any of them, or after `handle`, `take_effects` says what to do.
//! `drive` runs that loop against a `Platform` that answers at once.

mod core;
mod documents;
mod events;
mod jobs;
mod pending;
mod printer_list;
mod printers;
mod status;
mod text;
mod types;

pub use crate::core::{Core, Snapshot, Startup};
pub use crate::events::{Effect, Event, Platform, Timer, answer};
pub use crate::pending::PendingBacks;
pub use crate::types::*;
pub use text::*;

/// Performs the core's effects on `platform` and feeds back what it answers, until nothing is left to do.
pub fn drive(core: &mut Core, platform: &mut dyn Platform) {
    loop {
        let effects = core.take_effects();
        if effects.is_empty() {
            return;
        }
        for effect in effects {
            for event in platform.perform(effect) {
                core.handle(event);
            }
        }
    }
}
