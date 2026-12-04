//! The UniFFI surface of lazyprint-state, for C#.
//! Copyright (c) 2026 Alazy Inc. All rights reserved.
//!
//! One object, `StateCore`, wraps the state machine. Everything structured crosses as JSON text; the arguments that
//! are only a name, a number or a list of them are typed.
//!
//! Threading: the core never calls back into the host. An action or `handle` only changes the state and queues
//! effects; the host pulls them with `take_effects`, does the work, and feeds each answer back with `handle`. Make all
//! calls on one thread of the view model's choosing and never from inside another call. The mutex makes a misuse safe,
//! not meaningful: two threads interleaving actions still get a state nobody planned.
//!
//! Every method returns a `Result`, because Swift and C# abort the app on a panic from a method that declares no
//! error. A panic inside a call poisons the mutex; later calls recover it and go on with the state as it was left.
//!
//! JSON rules. Struct fields keep their Rust names (snake_case); an `Option` that is none is `null`; a tuple is an
//! array. An enum that carries data is `{"t": "Name", "c": payload}` and one of its unit variants is `{"t": "Name"}`;
//! an enum of unit variants only is the string of its variant name. A `Result` is `{"Ok": value}` or `{"Err": error}`.
//! Three things differ from that, because they are the settings file's own format: `PrintSettings` (and the
//! `UserPreset` and `PrinterPrefs` around it) writes camelCase keys and camelCase enum values (`"oneSided"`,
//! `"shrinkToFit"`), and `PrintTask` is its id (`"document"`, `"twoSided"`). Wherever settings are a job's or the
//! snapshot's, they also carry `copies`, `pageSelection` and `reverseOrder`, which the file leaves out.
//!
//! Startup, the argument of `StateCore::new`, is an object whose every field may be left out:
//! `{"platform": "Windows", "region": "CA", "settings_json": null, "printers_json": null, "presets_json": null,
//! "pending_backs_json": null, "lazy_scan_installed": true}`, the platform one of `"Windows"`, `"Mac"`, `"Ios"`
//! (whatever `AppPlatform` has), and the `*_json` fields the text of the files the app kept.
//!
//! Event, the argument of `handle`, and Effect, the elements of the array `take_effects` returns, are what the state
//! crate's `Event` and `Effect` enums are, in the form above: `{"t": "QueuesRead", "c": [queue, ...]}`,
//! `{"t": "PassEnded", "c": {"job_id": "job-1", "pass": 0, "outcome": {"t": "Done"}}}`,
//! `{"t": "SendPass", "c": {"job": sheet_job, "pass": 0, "demo_out_of_paper": false, "demo_duplex": false}}`.
//! A `SheetJob` leaves out its `plan`: the platform plans again from the job's settings and documents. The snapshot
//! leaves out `job_plan` for the same reason.

use lazyprint_layout::DuplexCheckAnswer;
use lazyprint_settings::{PrintTask, find_preset};
use lazyprint_state::{Core, Event, Startup};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard};

uniffi::setup_scaffolding!();

/// Why a call failed: the host sent something the core cannot read, or the core itself broke.
#[derive(Debug, uniffi::Error)]
pub enum StateError {
    Invalid { reason: String },
    Unexpected { reason: String },
}

impl fmt::Display for StateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid { reason } => write!(f, "invalid input: {reason}"),
            Self::Unexpected { reason } => write!(f, "unexpected error in native code: {reason}"),
        }
    }
}

impl std::error::Error for StateError {}

impl From<uniffi::UnexpectedUniFFICallbackError> for StateError {
    fn from(error: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::Unexpected {
            reason: error.reason,
        }
    }
}

fn invalid(reason: impl fmt::Display) -> StateError {
    StateError::Invalid {
        reason: reason.to_string(),
    }
}

fn json_of<T: Serialize>(value: &T) -> Result<String, StateError> {
    serde_json::to_string(value).map_err(|e| StateError::Unexpected {
        reason: e.to_string(),
    })
}

fn from_json<T: DeserializeOwned>(text: &str) -> Result<T, StateError> {
    serde_json::from_str(text).map_err(invalid)
}

/// Two lists that are one list of pairs, which UniFFI cannot carry as arguments.
fn pairs(names: Vec<String>, reasons: Vec<String>) -> Result<Vec<(String, String)>, StateError> {
    if names.len() != reasons.len() {
        return Err(invalid("a name has no reason, or a reason no name"));
    }
    Ok(names.into_iter().zip(reasons).collect())
}

fn indexes(list: &[u32]) -> Vec<usize> {
    list.iter().map(|&i| i as usize).collect()
}

fn task_of(id: &str) -> Result<PrintTask, StateError> {
    PrintTask::parse(Some(id)).ok_or_else(|| invalid(format!("no preset has the id {id}")))
}

/// The variant name of a unit-only enum, as serde writes it.
fn name_of<T: Serialize>(value: &T) -> Result<String, StateError> {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(name)) => Ok(name),
        _ => Err(StateError::Unexpected {
            reason: "not a plain name".into(),
        }),
    }
}

/// Lazy Print's state machine.
#[derive(uniffi::Object)]
pub struct StateCore {
    inner: Mutex<Core>,
}

impl StateCore {
    /// A call that panicked leaves the lock poisoned. The state is plain data, so the next call takes it as it was left
    /// instead of failing every call from then on; the host reports the panic itself.
    fn core(&self) -> Result<MutexGuard<'_, Core>, StateError> {
        Ok(self.inner.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

#[uniffi::export]
impl StateCore {
    /// Starts from a Startup in JSON; every field of it may be left out.
    #[uniffi::constructor]
    pub fn new(startup_json: String) -> Result<Arc<Self>, StateError> {
        let startup: Startup = from_json(&startup_json)?;
        Ok(Arc::new(Self {
            inner: Mutex::new(Core::new(startup)),
        }))
    }

    /// Feeds back what an effect was answered with: one Event as JSON.
    pub fn handle(&self, event_json: String) -> Result<(), StateError> {
        let event: Event = from_json(&event_json)?;
        self.core()?.handle(event);
        Ok(())
    }

    /// What the platform has to do now, as a JSON array of Effect; the core forgets them once given.
    pub fn take_effects(&self) -> Result<String, StateError> {
        json_of(&self.core()?.take_effects())
    }

    /// Everything a view shows, as a JSON Snapshot.
    pub fn snapshot(&self) -> Result<String, StateError> {
        json_of(&self.core()?.snapshot())
    }

    // MARK: Files

    /// `not_added_names[i]` is a file the host could not take, with `not_added_reasons[i]` as the reason.
    pub fn add_files(
        &self,
        paths: Vec<String>,
        not_added_names: Vec<String>,
        not_added_reasons: Vec<String>,
    ) -> Result<(), StateError> {
        let not_added = pairs(not_added_names, not_added_reasons)?;
        self.core()?.add_files(paths, not_added);
        Ok(())
    }

    pub fn begin_adding_files(&self) -> Result<(), StateError> {
        self.core()?.begin_adding_files();
        Ok(())
    }

    pub fn end_adding_files(&self) -> Result<(), StateError> {
        self.core()?.end_adding_files();
        Ok(())
    }

    pub fn report_not_added(
        &self,
        names: Vec<String>,
        reasons: Vec<String>,
    ) -> Result<(), StateError> {
        let failed = pairs(names, reasons)?;
        self.core()?.report_not_added(&failed);
        Ok(())
    }

    pub fn report_unreadable(&self, names: Vec<String>) -> Result<(), StateError> {
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        self.core()?.report_unreadable(&names);
        Ok(())
    }

    pub fn submit_password(&self, password: String) -> Result<(), StateError> {
        self.core()?.submit_password(&password);
        Ok(())
    }

    pub fn skip_password(&self) -> Result<(), StateError> {
        self.core()?.skip_password();
        Ok(())
    }

    pub fn remove(&self, index: u32) -> Result<(), StateError> {
        self.core()?.remove(index as usize);
        Ok(())
    }

    pub fn move_document(&self, index: u32, offset: i32) -> Result<(), StateError> {
        self.core()?.move_document(index as usize, offset);
        Ok(())
    }

    pub fn can_turn(&self) -> Result<bool, StateError> {
        Ok(self.core()?.can_turn())
    }

    pub fn can_turn_pages(&self, sides: Vec<u32>) -> Result<bool, StateError> {
        Ok(self.core()?.can_turn_pages(&indexes(&sides)))
    }

    pub fn turn(&self, index: u32, quarter: i32) -> Result<(), StateError> {
        self.core()?.turn(index as usize, quarter);
        Ok(())
    }

    pub fn turn_pages(&self, sides: Vec<u32>, quarter: i32) -> Result<(), StateError> {
        self.core()?.turn_pages(&indexes(&sides), quarter);
        Ok(())
    }

    pub fn cancel_load(&self) -> Result<(), StateError> {
        self.core()?.cancel_load();
        Ok(())
    }

    pub fn set_lazy_scan_installed(&self, installed: bool) -> Result<(), StateError> {
        self.core()?.set_lazy_scan_installed(installed);
        Ok(())
    }

    pub fn restore_backs(&self) -> Result<(), StateError> {
        self.core()?.restore_backs();
        Ok(())
    }

    pub fn has_backs_waiting(&self) -> Result<bool, StateError> {
        Ok(self.core()?.has_backs_waiting())
    }

    pub fn page_count(&self) -> Result<u32, StateError> {
        Ok(self.core()?.page_count() as u32)
    }

    pub fn photos_only(&self) -> Result<bool, StateError> {
        Ok(self.core()?.photos_only())
    }

    pub fn set_page_range(&self, text: String) -> Result<(), StateError> {
        self.core()?.set_page_range(&text);
        Ok(())
    }

    pub fn set_preview_side(&self, side: u32) -> Result<(), StateError> {
        self.core()?.set_preview_side(side as usize);
        Ok(())
    }

    // MARK: Settings and presets

    /// `settings_json` is a PrintSettings in the settings file's format; `copies`, `pageSelection` and `reverseOrder`
    /// are read too when they are there.
    pub fn set_settings(&self, settings_json: String) -> Result<(), StateError> {
        let value: serde_json::Value = from_json(&settings_json)?;
        let settings = lazyprint_settings::whole::deserialize(value).map_err(invalid)?;
        self.core()?.set_settings(settings);
        Ok(())
    }

    pub fn flush_settings(&self) -> Result<(), StateError> {
        self.core()?.flush_settings();
        Ok(())
    }

    /// `task_id` is a preset's id: "document", "twoSided", "booklet", "handouts", "photos", "photoSheet", "testPage",
    /// "scanAndPrint" or "fromPhone".
    pub fn start_task(&self, task_id: String) -> Result<(), StateError> {
        let task = task_of(&task_id)?;
        self.core()?.start_task(task);
        Ok(())
    }

    pub fn clear_task(&self) -> Result<(), StateError> {
        self.core()?.clear_task();
        Ok(())
    }

    /// None when the preset can be used, else why not.
    pub fn task_availability(&self, task_id: String) -> Result<Option<String>, StateError> {
        let task = task_of(&task_id)?;
        Ok(self.core()?.task_availability(task).err().map(String::from))
    }

    /// The PresetNameCheck as its name: "Ok", "Empty", "BuiltIn" or "Exists".
    pub fn save_preset(&self, name: String, replace: bool) -> Result<String, StateError> {
        name_of(&self.core()?.save_preset(&name, replace))
    }

    pub fn apply_preset(&self, name: String) -> Result<(), StateError> {
        self.core()?.apply_preset(&name);
        Ok(())
    }

    /// The PresetNameCheck of the new name, as for `save_preset`.
    pub fn rename_preset(&self, name: String, new_name: String) -> Result<String, StateError> {
        name_of(&self.core()?.rename_preset(&name, &new_name))
    }

    pub fn delete_preset(&self, name: String) -> Result<(), StateError> {
        self.core()?.delete_preset(&name);
        Ok(())
    }

    /// Whether the user preset of that name is the one applied and nothing was changed since.
    pub fn is_current(&self, name: String) -> Result<bool, StateError> {
        let core = self.core()?;
        Ok(find_preset(core.user_presets(), &name).is_some_and(|p| core.is_current(p)))
    }

    /// The chosen printer's remembered choices, as a JSON PrinterPrefs.
    pub fn selected_prefs(&self) -> Result<String, StateError> {
        json_of(&self.core()?.selected_prefs())
    }

    pub fn is_first_run(&self) -> Result<bool, StateError> {
        Ok(self.core()?.is_first_run())
    }

    // MARK: Printers

    pub fn refresh_printers(&self) -> Result<(), StateError> {
        self.core()?.refresh_printers();
        Ok(())
    }

    pub fn select_printer(&self, id: String) -> Result<(), StateError> {
        self.core()?.select_printer(&id);
        Ok(())
    }

    pub fn has_real_printers(&self) -> Result<bool, StateError> {
        Ok(self.core()?.has_real_printers())
    }

    pub fn missing_printer_message(&self) -> Result<Option<String>, StateError> {
        Ok(self.core()?.missing_printer_message())
    }

    pub fn set_demo_duplex(&self, on: bool) -> Result<(), StateError> {
        self.core()?.set_demo_duplex(on);
        Ok(())
    }

    pub fn set_demo_out_of_paper(&self, on: bool) -> Result<(), StateError> {
        self.core()?.set_demo_out_of_paper(on);
        Ok(())
    }

    pub fn demo_out_of_paper(&self) -> Result<bool, StateError> {
        Ok(self.core()?.demo_out_of_paper())
    }

    pub fn start_network(&self) -> Result<(), StateError> {
        self.core()?.start_network();
        Ok(())
    }

    pub fn refresh_network_status(&self, only_new: bool) -> Result<(), StateError> {
        self.core()?.refresh_network_status(only_new);
        Ok(())
    }

    pub fn trust_certificate(&self) -> Result<(), StateError> {
        self.core()?.trust_certificate();
        Ok(())
    }

    pub fn decline_certificate(&self) -> Result<(), StateError> {
        self.core()?.decline_certificate();
        Ok(())
    }

    /// `address_json` is a PrinterAddress.
    pub fn select_added(&self, address_json: String) -> Result<(), StateError> {
        let address = from_json(&address_json)?;
        self.core()?.select_added(&address);
        Ok(())
    }

    // MARK: Printing

    pub fn print(&self) -> Result<(), StateError> {
        self.core()?.print();
        Ok(())
    }

    pub fn print_label(&self) -> Result<String, StateError> {
        Ok(self.core()?.print_label())
    }

    pub fn print_disabled_reason(&self) -> Result<Option<String>, StateError> {
        Ok(self.core()?.print_disabled_reason())
    }

    pub fn can_print(&self) -> Result<bool, StateError> {
        Ok(self.core()?.can_print())
    }

    pub fn cancel_running_job(&self) -> Result<(), StateError> {
        self.core()?.cancel_running_job();
        Ok(())
    }

    pub fn cancel_job(&self, id: String) -> Result<(), StateError> {
        self.core()?.cancel_job(&id);
        Ok(())
    }

    pub fn print_again(&self, record_id: String) -> Result<(), StateError> {
        self.core()?.print_again(&record_id);
        Ok(())
    }

    pub fn test_page_block(&self) -> Result<Option<String>, StateError> {
        Ok(self.core()?.test_page_block().map(String::from))
    }

    pub fn print_test_page(&self) -> Result<(), StateError> {
        self.core()?.print_test_page();
        Ok(())
    }

    /// The job for saving the plan as a PDF, as a JSON SheetJob; none when there is nothing to print.
    pub fn current_sheet_job(&self) -> Result<Option<String>, StateError> {
        self.core()?
            .current_sheet_job()
            .map(|job| json_of(&job))
            .transpose()
    }

    // MARK: Two-sided by hand

    pub fn print_backs(&self) -> Result<(), StateError> {
        self.core()?.print_backs();
        Ok(())
    }

    pub fn check_duplex(&self) -> Result<(), StateError> {
        self.core()?.check_duplex();
        Ok(())
    }

    pub fn print_check_back(&self) -> Result<(), StateError> {
        self.core()?.print_check_back();
        Ok(())
    }

    /// `answer` is a DuplexCheckAnswer's name: "SameEdge", "OppositeEdges" or "BothOnOneSide".
    pub fn answer_duplex_check(&self, answer: String) -> Result<(), StateError> {
        let answer: DuplexCheckAnswer = from_json(&json_of(&answer)?)?;
        self.core()?.answer_duplex_check(answer);
        Ok(())
    }

    pub fn cancel_manual_duplex(&self) -> Result<(), StateError> {
        self.core()?.cancel_manual_duplex();
        Ok(())
    }

    pub fn duplex_title(&self) -> Result<String, StateError> {
        Ok(self.core()?.duplex_title().to_string())
    }

    // MARK: Messages

    pub fn show_error(&self, title: String, message: String) -> Result<(), StateError> {
        self.core()?.show_error(&title, &message);
        Ok(())
    }

    pub fn show_notice(
        &self,
        title: String,
        message: String,
        keep_sent: bool,
    ) -> Result<(), StateError> {
        self.core()?.notice(&title, &message, keep_sent);
        Ok(())
    }

    pub fn dismiss_error(&self) -> Result<(), StateError> {
        self.core()?.dismiss_error();
        Ok(())
    }

    pub fn dismiss_sent(&self) -> Result<(), StateError> {
        self.core()?.dismiss_sent();
        Ok(())
    }

    pub fn status_message(&self) -> Result<String, StateError> {
        Ok(self.core()?.status_message())
    }

    pub fn errors_shown(&self) -> Result<u32, StateError> {
        Ok(self.core()?.errors_shown())
    }

    pub fn error_detail_since(&self, count: u32) -> Result<Option<String>, StateError> {
        Ok(self.core()?.error_detail_since(count).map(String::from))
    }
}

/// Reads a Get-Printer-Attributes response (the IPP message, without the HTTP around it) into a JSON Capabilities. The
/// response's status is not looked at: a refusal reads as a printer that says nothing.
#[uniffi::export]
pub fn parse_capabilities(ipp_response: Vec<u8>) -> Result<String, StateError> {
    let (message, _) = lazy_ipp::codec::Message::decode(&ipp_response)
        .map_err(|_| invalid("not an IPP message"))?;
    json_of(&lazy_ipp::capabilities::Capabilities::from_message(
        &message,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_after_a_panic_still_works() {
        let core = StateCore::new("{}".into()).unwrap();
        let held = core.clone();
        let _ = std::thread::spawn(move || {
            let _guard = held.inner.lock().unwrap();
            panic!("inside the core");
        })
        .join();
        assert!(core.inner.is_poisoned());

        core.show_error("Title".into(), "Detail".into()).unwrap();
        assert!(core.snapshot().unwrap().contains("\"Detail\""));
    }
}
