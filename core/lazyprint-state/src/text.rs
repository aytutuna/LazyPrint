//! The sentences the window shows, as the Swift and C# twins word them.

pub const NO_PRINTER_REASON: &str = "Needs a printer";
pub const NO_PAGES_REASON: &str = "No pages to print";
pub const NO_PRINTER_MESSAGE: &str = "No printer is set up. Add a printer, then try again.";
pub const LOST_CONTACT_MESSAGE: &str = "The job was sent before the printer stopped answering. Check the printer before printing it again.";
pub const PRINTED: &str = "Printed";
pub const CANCELING: &str = "Canceling\u{2026}";
pub const LOAD_BACKS: &str = "Load the backs";
pub const FILES_QUEUED_TITLE: &str = "Files waiting";
pub const FILES_QUEUED: &str = "They are added when the job ends.";
pub const FINISH_TWO_SIDED: &str = "Finish the two-sided job first";
pub const BACKGROUND_EXPIRED: &str =
    "Lazy Print ran out of time in the background. Print again to finish.";
pub const BACKGROUND_EXPIRED_BACKS: &str =
    "Lazy Print ran out of time in the background. Print the backs again to finish.";
pub const BACKGROUND_EXPIRED_CHECK: &str =
    "Lazy Print ran out of time in the background. Print the check sheet again from the card.";
pub const CHECK_TITLE: &str = "Check with one sheet";
pub const CHECK_QUESTION: &str = "Do the arrows on both sides point to the same edge?";
pub const LOCKED_PDF: &str = "This PDF is locked. Open it in a PDF app and print it from there.";
pub const UNREADABLE: &str = "Lazy Print can't read this file.";
pub const OPENING_FILES: &str = "Opening files\u{2026}";
pub const LOOKING_FOR_PRINTERS: &str = "Looking for printers\u{2026}";
pub const TOO_OLD: &str = "This job is too old to print again. Add its files again.";

pub fn looking_for(printer: &str) -> String {
    format!("Looking for {printer}\u{2026}")
}

pub fn printer_not_found(printer: &str) -> String {
    format!("{printer} was not found")
}

pub fn lost_contact_title(printer: &str) -> String {
    format!("Lost contact with {printer}")
}

pub fn ready(task_title: &str) -> String {
    format!("Ready for \u{201C}{task_title}\u{201D}.")
}

pub fn sheet_count(sheets: usize, copies: i32) -> String {
    let mut text = format!("{sheets} sheet{}", if sheets == 1 { "" } else { "s" });
    if copies > 1 {
        text.push_str(&format!(" \u{00D7} {copies}"));
    }
    text
}

pub fn sent(sheets: usize, copies: i32, printer: &str) -> String {
    format!("Sent {} to {printer}", sheet_count(sheets, copies))
}

pub fn printing(sheet: usize, of: usize) -> String {
    format!("Printing {sheet} of {of}")
}

pub fn preparing(sheet: usize, of: usize) -> String {
    format!("Preparing {sheet} of {of}")
}

pub fn waiting(printer: &str, reason: Option<&str>) -> String {
    match reason {
        Some(reason) => format!("Waiting for {printer}: {reason}"),
        None => format!("Waiting for {printer}"),
    }
}

pub fn job_name(names: &[&str]) -> String {
    if names.len() > 1 {
        format!("{} and {} more", names[0], names.len() - 1)
    } else {
        names[0].to_string()
    }
}

pub fn password_left_out(name: &str) -> String {
    format!("{name} is locked, so it was left out.")
}

pub fn busy_printing() -> &'static str {
    "Printing\u{2026}"
}
