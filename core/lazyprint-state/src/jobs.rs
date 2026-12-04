//! The job that goes to the printer, the Jobs tab, and two-sided printing done by hand.

use crate::core::Core;
use crate::events::Effect;
use crate::pending::PendingBacks;
use crate::text;
use crate::types::*;
use lazy_ipp::capabilities::Capabilities;
use lazy_ipp::problems::Problem;
use lazy_ipp::trust::{CertificateError, Verdict};
use lazyprint_jobs::{JobContext, JobPlan, JobState};
use lazyprint_layout::{
    DuplexCheckAnswer, DuplexPass, PrintableArea, Sheet, SheetPlan, SheetSide, clamp_copies,
    learn_paper_path, reload_instruction,
};
use lazyprint_settings::{AppPlatform, PrintSettings, PrinterPrefs};

/// Jobs that can be printed again; each keeps its documents open, so the oldest are let go of.
const KEPT_AGAIN: usize = 10;

/// What a job was made from, so Print again can make it once more.
#[derive(Clone, Debug)]
pub(crate) struct JobInputs {
    pub printer: PrinterInfo,
    pub capabilities: Option<Capabilities>,
    pub settings: PrintSettings,
    pub documents: Vec<Document>,
    pub range: Option<Vec<usize>>,
    pub name: String,
}

/// A job of sides the platform draws from items alone (the test page, the two-sided check).
#[derive(Clone, Debug)]
pub(crate) struct ItemsJob {
    pub name: String,
    pub printer: PrinterInfo,
    pub capabilities: Option<Capabilities>,
    pub kind: JobKind,
    pub settings: PrintSettings,
    pub area: PrintableArea,
    pub announce: bool,
}

#[derive(Clone, Debug)]
pub(crate) enum Again {
    Documents(JobInputs),
    Items(ItemsJob),
}

/// A two-sided job whose fronts are printed: the job to print the backs with, and the card it waits on.
#[derive(Clone, Debug)]
pub(crate) struct ManualRun {
    pub inputs: JobInputs,
    pub job: SheetJob,
    pub record_id: String,
    pub step: DuplexStep,
}

/// What follows a pass that finished.
#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant)]
pub(crate) enum Then {
    Documents(JobInputs),
    Backs,
    Items { announce: bool },
    CheckFront,
    CheckBack,
}

pub(crate) struct Run {
    pub job: SheetJob,
    pub pass: usize,
    pub sides: usize,
    pub timed_out: bool,
    pub cancel_requested: bool,
    pub awaiting_certificate: Option<CertificateError>,
    pub certificate_asked: bool,
    pub then: Then,
}

fn certificate_message(c: &CertificateError) -> String {
    match c.verdict {
        Verdict::Changed => format!(
            "The security certificate of {} has changed since you trusted it, so Lazy Print did not connect. A firmware update or a reset of the printer can change it, but so can another device pretending to be your printer.",
            c.device_name
        ),
        Verdict::Invalid => format!(
            "{} did not present a usable security certificate, so Lazy Print did not connect.",
            c.device_name
        ),
        _ => format!(
            "{} uses a security certificate that has not been trusted yet, so Lazy Print did not connect.",
            c.device_name
        ),
    }
}

fn problem(title: &str, advice: &str, is_error: bool) -> Problem {
    Problem {
        title: title.into(),
        advice: advice.into(),
        is_error,
    }
}

/// What a failed pass tells the error bar: the message, the condition behind it when it says, and whether it says
/// anything about reaching the printer.
struct Failure {
    message: String,
    problem: Option<Problem>,
    about_printer: bool,
}

/// The failure of an error, and whether the bar offers the troubleshooter for it by itself.
fn failure_of(error: &PassError) -> (Failure, bool) {
    match error {
        PassError::Problem(p) => (
            Failure {
                message: p.advice.clone(),
                problem: Some(p.clone()),
                about_printer: true,
            },
            true,
        ),
        PassError::Print(e) => {
            let known = match e {
                PrintError::Busy => Some(problem(
                    "Printer busy",
                    "Wait until it has finished, then print again.",
                    true,
                )),
                PrintError::NeedsDriver => Some(problem(
                    "Needs its driver",
                    "Install the maker's driver, then print again.",
                    true,
                )),
                PrintError::NeedsSignIn => Some(problem(
                    "Needs a sign-in",
                    "Lazy Print can't sign in to printers yet.",
                    true,
                )),
                PrintError::CertificateChanged => Some(problem(
                    "Certificate changed",
                    "Check the printer, then trust it again.",
                    true,
                )),
                _ => None,
            };
            let about = !matches!(e, PrintError::BadRaster | PrintError::Unreadable(_));
            (
                Failure {
                    message: e.message(),
                    problem: known,
                    about_printer: about,
                },
                true,
            )
        }
        PassError::Certificate(c) => (
            Failure {
                message: certificate_message(c),
                problem: Some(if c.verdict == Verdict::Changed {
                    problem(
                        "Certificate changed",
                        "Check the printer, then trust it again.",
                        true,
                    )
                } else {
                    problem(
                        "Certificate not trusted",
                        "Print again and trust the printer when asked.",
                        false,
                    )
                }),
                about_printer: true,
            },
            false,
        ),
        PassError::Other(m) => (
            Failure {
                message: m.clone(),
                problem: None,
                about_printer: true,
            },
            false,
        ),
    }
}

fn items_job(id: String, item: &ItemsJob) -> SheetJob {
    let empty = SheetSide::default();
    let sheets = vec![Sheet {
        front: empty.clone(),
        back: None,
    }];
    let plan = JobPlan {
        plan: SheetPlan {
            area: item.area,
            sheets,
            duplex: false,
            warnings: Vec::new(),
            printed_scale: 100,
        },
        manual_duplex: false,
        passes: vec![DuplexPass {
            sides: vec![empty],
            marked: Vec::new(),
        }],
        copies_in_job: 1,
        notes: Vec::new(),
    };
    SheetJob {
        id,
        name: item.name.clone(),
        kind: item.kind,
        printer: item.printer.clone(),
        capabilities: item.capabilities.clone(),
        settings: item.settings.clone(),
        plan,
        range: None,
        documents: Vec::new(),
    }
}

/// The part of the user's settings a sheet of items takes: the paper and its margins.
pub(crate) fn item_settings(user: &PrintSettings) -> PrintSettings {
    let mut kept = PrintSettings::default();
    kept.paper_id = user.paper_id.clone();
    kept.media_type = user.media_type.clone();
    kept.media_source = user.media_source.clone();
    kept.margin = user.margin;
    kept.set_margin_mm(user.margin_mm());
    kept
}

/// How many times each side comes out, whoever makes the copies.
fn copies_of(job: &SheetJob) -> usize {
    let repeats = if job.plan.copies_in_job > 1 || job.kind != JobKind::Documents {
        1
    } else {
        clamp_copies(job.settings.copies)
    };
    repeats.max(job.plan.copies_in_job) as usize
}

impl Core {
    // MARK: The Print button

    /// What the Print button says it does: "Print", "Print 5 sheets", "Print 5 sheets x 3", "Print the fronts".
    pub fn print_label(&self) -> String {
        let Some(plan) = &self.job_plan else {
            return "Print".into();
        };
        if plan.manual_duplex {
            return "Print the fronts".into();
        }
        let sheets = plan.plan.sheets.len();
        if sheets == 0 {
            "Print".into()
        } else {
            format!("Print {}", text::sheet_count(sheets, self.settings.copies))
        }
    }

    /// Why Print is greyed out; none when it can run.
    pub fn print_disabled_reason(&self) -> Option<String> {
        if self.is_busy {
            return Some(text::busy_printing().into());
        }
        if self.is_adding_files() {
            return Some(text::OPENING_FILES.into());
        }
        if self.manual.is_some() {
            return Some(text::FINISH_TWO_SIDED.into());
        }
        if let Some(missing) = self.missing_printer_message() {
            return Some(missing);
        }
        if self.selected_printer().is_none() {
            return Some(text::NO_PRINTER_REASON.into());
        }
        if self.documents.is_empty() {
            return Some("Add files to print".into());
        }
        if self
            .job_plan
            .as_ref()
            .is_some_and(|p| p.plan.sheets.is_empty())
        {
            return Some(text::NO_PAGES_REASON.into());
        }
        self.page_range_error()
    }

    pub fn can_print(&self) -> bool {
        self.print_disabled_reason().is_none()
    }

    pub fn print(&mut self) {
        self.revision += 1;
        let Some(printer) = self.selected_printer().cloned() else {
            return;
        };
        if !self.can_print() || self.job_plan.is_none() {
            return;
        }
        let names: Vec<&str> = self
            .documents
            .iter()
            .map(|d| d.loaded.name.as_str())
            .collect();
        let inputs = JobInputs {
            printer,
            capabilities: self.capabilities.clone(),
            settings: self.settings.clone(),
            range: self.page_range_indexes(),
            name: text::job_name(&names),
            documents: self.documents.clone(),
        };
        self.print_documents(inputs);
    }

    pub(crate) fn new_job_id(&mut self) -> String {
        format!("job-{}", self.new_id())
    }

    /// Plans and prints the documents. A job done by hand prints its fronts and then waits on the two-sided card for
    /// the backs; any other job is done when its pass is. The plan is made from what is known of the printer now,
    /// which Print again relies on.
    fn print_documents(&mut self, inputs: JobInputs) {
        self.clear_messages();
        let id = self.new_job_id();
        let job = self.sheet_job(&inputs, &id);
        self.add_record(&job);
        self.keep_again(&id, Again::Documents(inputs.clone()));
        self.start_pass(job, 0, Then::Documents(inputs));
    }

    pub(crate) fn sheet_job(&self, inputs: &JobInputs, id: &str) -> SheetJob {
        let printer = self
            .printers
            .iter()
            .find(|p| p.id == inputs.printer.id)
            .unwrap_or(&inputs.printer)
            .clone();
        let caps = self
            .caps_by_id
            .get(&printer.id)
            .cloned()
            .or_else(|| inputs.capabilities.clone());
        let plan = self.plan_for(
            Some(&printer),
            caps.as_ref(),
            &inputs.documents,
            inputs.range.as_deref(),
            &inputs.settings,
            &self.prefs_of(&printer.id).paper_path,
        );
        SheetJob {
            id: id.into(),
            name: inputs.name.clone(),
            kind: JobKind::Documents,
            printer,
            capabilities: caps,
            settings: inputs.settings.clone(),
            plan,
            range: inputs.range.clone(),
            documents: inputs.documents.clone(),
        }
    }

    fn keep_again(&mut self, id: &str, again: Again) {
        self.again.push((id.into(), again));
        while self.again.len() > KEPT_AGAIN {
            self.again.remove(0);
        }
    }

    /// A line for the Jobs tab, at its top.
    pub(crate) fn add_record(&mut self, job: &SheetJob) {
        self.jobs.insert(
            0,
            JobRecord {
                id: job.id.clone(),
                name: job.name.clone(),
                printer_name: job.printer.name.clone(),
                sheets: job.plan.plan.sheets.len(),
                copies: job.settings.copies,
                state: JobState::Preparing,
                detail: None,
            },
        );
    }

    pub(crate) fn set_job(&mut self, id: &str, state: JobState, detail: Option<String>) {
        if let Some(record) = self.jobs.iter_mut().find(|r| r.id == id) {
            record.state = state;
            record.detail = detail;
        }
    }

    fn sent(&mut self, id: &str, printer_name: &str) {
        let Some(record) = self.jobs.iter().find(|r| r.id == id).cloned() else {
            return;
        };
        let warning = (record.state == JobState::Done)
            .then(|| record.detail.clone())
            .flatten();
        self.set_job(id, JobState::Done, warning.clone());
        self.status_override = Some(warning.unwrap_or_else(|| text::PRINTED.into()));
        self.sent_message = Some(text::sent(record.sheets, record.copies, printer_name));
    }

    // MARK: Running a pass

    /// Sends one pass of the job and follows the printer until it has it all; `then` is what comes after it, if it
    /// finished.
    fn start_pass(&mut self, job: SheetJob, pass: usize, then: Then) {
        let sides = (job.plan.passes[pass].sides.len() * copies_of(&job)).max(1);
        self.is_busy = true;
        self.canceling = false;
        self.sides_done = 0;
        self.set_job(&job.id.clone(), JobState::Sending, None);
        self.status_override = Some(text::printing(1, sides));
        self.out.push(Effect::SendPass {
            job: Box::new(job.clone()),
            pass,
            demo_out_of_paper: self.demo_out_of_paper,
            demo_duplex: self.demo_duplex,
        });
        self.out.push(Effect::BeginBackground {
            job_id: job.id.clone(),
        });
        self.run = Some(Run {
            job,
            pass,
            sides,
            timed_out: false,
            cancel_requested: false,
            awaiting_certificate: None,
            certificate_asked: false,
            then,
        });
    }

    /// The system's background time is nearly up: the pass is stopped as Cancel stops it, and the bar says why.
    pub(crate) fn background_expired(&mut self, job_id: &str) {
        let Some(run) = self.run.as_mut().filter(|r| r.job.id == job_id) else {
            return;
        };
        run.timed_out = true;
        run.cancel_requested = true;
        // A job waiting on the answer about a certificate has no pass running: the wait ends as a no.
        if run.awaiting_certificate.is_some() {
            self.certificate_request = None;
            self.certificate_printer = None;
            self.certificate_wait_ends(false);
            return;
        }
        let pass = run.pass;
        self.out.push(Effect::CancelPass {
            job_id: job_id.into(),
            pass,
        });
    }

    /// What the printer says of the pass while it runs. A report that comes after the pass has ended is dropped.
    pub(crate) fn progress(&mut self, job_id: &str, pass: usize, status: JobStatus) {
        if self.canceling {
            return;
        }
        // A report of another pass of the job, say the fronts' after the backs were sent, is old.
        if self
            .run
            .as_ref()
            .is_some_and(|r| r.job.id == job_id && r.pass != pass)
        {
            return;
        }
        let running = self.run.as_ref().is_some_and(|r| r.job.id == job_id);
        // A last report can land after the pass has returned: it still carries the printer's warning.
        if status.state == JobState::Done {
            let known = self
                .jobs
                .iter()
                .find(|r| r.id == job_id)
                .is_some_and(|r| running || r.state == JobState::Done);
            if known {
                self.set_job(job_id, JobState::Done, status.detail);
            }
            return;
        }
        let Some(run) = self.run.as_ref().filter(|r| r.job.id == job_id) else {
            return;
        };
        let (sides, printer) = (run.sides, run.job.printer.name.clone());
        self.sides_done = self.sides_done.max(status.sides_done);
        self.can_cancel_job = status.cancelable;
        self.set_job(job_id, status.state, status.detail.clone());
        let next = (self.sides_done + 1).min(sides);
        self.status_override = match (status.state, &status.detail) {
            (JobState::NeedsUser, Some(detail)) => Some(detail.clone()),
            (JobState::Waiting, _) => Some(text::waiting(&printer, status.detail.as_deref())),
            (JobState::Preparing, _) => Some(text::preparing(next, sides)),
            _ => Some(text::printing(next, sides)),
        };
    }

    pub(crate) fn pass_ended(&mut self, job_id: &str, pass: usize, outcome: PassOutcome) {
        if !self
            .run
            .as_ref()
            .is_some_and(|r| r.job.id == job_id && r.pass == pass)
        {
            return;
        }
        let mut run = self.run.take().expect("the run was checked");
        // A pass that was asked to stop ends as canceled, whatever else it reports.
        let outcome = match outcome {
            PassOutcome::Failed(_) if run.cancel_requested => PassOutcome::Canceled,
            other => other,
        };
        let mut done = false;
        match outcome {
            PassOutcome::Done => done = true,
            PassOutcome::Canceled => {
                let stopped = self
                    .jobs
                    .iter()
                    .find(|r| r.id == job_id && r.state == JobState::Canceled)
                    .and_then(|r| r.detail.clone());
                self.set_job(job_id, JobState::Canceled, stopped);
                self.status_override = None;
                if run.timed_out {
                    // The card holds the job: Print and Print again wait, so its own buttons are what is left to press.
                    let backs = run.job.plan.manual_duplex && run.pass == 1;
                    let check = self.manual.as_ref().is_some_and(|m| m.record_id != job_id);
                    let message = if backs {
                        text::BACKGROUND_EXPIRED_BACKS
                    } else if check {
                        text::BACKGROUND_EXPIRED_CHECK
                    } else {
                        text::BACKGROUND_EXPIRED
                    };
                    self.show_failure("Printing stopped", message, None, false, false);
                }
            }
            PassOutcome::Failed(PassError::Certificate(c))
                if c.can_trust() && !run.certificate_asked =>
            {
                // The job waits for the user's answer about a printer whose certificate is new or has changed.
                self.certificate_request = Some(CertificateRequest {
                    device_uuid: c.device_uuid.clone().or_else(|| {
                        run.job
                            .printer
                            .ipp_endpoint
                            .as_ref()
                            .and_then(|e| e.uuid().map(String::from))
                    }),
                    name: run.job.printer.name.clone(),
                    certificate: c.clone(),
                });
                self.certificate_printer = Some(run.job.printer.clone());
                run.awaiting_certificate = Some(c);
                self.run = Some(run);
                return;
            }
            PassOutcome::Failed(error) => {
                // A printer that does not connect may have a new address.
                if let PassError::Print(PrintError::Unreachable { .. }) = &error
                    && run.job.printer.route == PrinterRoute::Ipp
                    && let Some(endpoint) = run.job.printer.ipp_endpoint.clone()
                {
                    self.out.push(Effect::ResolveAgain { endpoint });
                }
                self.failed(job_id, &error);
            }
        }
        self.out.push(Effect::EndBackground {
            job_id: job_id.into(),
        });
        self.is_busy = false;
        self.can_cancel_job = true;
        if run.job.printer.route == PrinterRoute::Demo {
            self.rebuild_printers();
        }
        self.after_pass(&run, done);
        self.add_queued_files();
    }

    fn after_pass(&mut self, run: &Run, done: bool) {
        let id = run.job.id.clone();
        let printer_name = run.job.printer.name.clone();
        match &run.then {
            Then::Documents(inputs) if done => {
                if run.job.plan.manual_duplex {
                    self.set_manual(Some(ManualRun {
                        inputs: inputs.clone(),
                        job: run.job.clone(),
                        record_id: id.clone(),
                        step: DuplexStep::Reload,
                    }));
                    self.set_job(&id, JobState::NeedsUser, Some(text::LOAD_BACKS.into()));
                    self.status_override = Some(text::LOAD_BACKS.into());
                } else {
                    self.sent(&id, &printer_name);
                }
            }
            Then::Backs if done => {
                self.set_manual(None);
                self.sent(&id, &printer_name);
            }
            Then::Items { announce } if done => {
                if *announce {
                    self.sent(&id, &printer_name);
                } else {
                    self.set_job(&id, JobState::Done, None);
                }
            }
            Then::CheckFront | Then::CheckBack => {
                if done {
                    self.set_job(&id, JobState::Done, None);
                    let step = if matches!(run.then, Then::CheckFront) {
                        DuplexStep::CheckBack
                    } else {
                        DuplexStep::CheckAnswer
                    };
                    self.set_step(step);
                }
                self.status_override = Some(self.duplex_title().into());
            }
            _ => {}
        }
    }

    fn failed(&mut self, job_id: &str, error: &PassError) {
        let (failure, offer) = failure_of(error);
        self.set_job(job_id, JobState::Failed, Some(failure.message.clone()));
        self.status_override = None;
        let mut title = "Couldn't print".to_string();
        if let PassError::Print(PrintError::LostContact { name }) = error {
            title = text::lost_contact_title(name);
        }
        self.show_failure(
            &title,
            &failure.message,
            failure.problem,
            failure.about_printer,
            offer,
        );
    }

    /// The user answered the question about a certificate while a pass waited for it. True when one was waiting.
    pub(crate) fn certificate_wait_ends(&mut self, trusted: bool) -> bool {
        let Some(run) = self.run.as_mut() else {
            return false;
        };
        let Some(certificate) = run.awaiting_certificate.take() else {
            return false;
        };
        run.certificate_asked = true;
        if trusted {
            let (job, pass) = (run.job.clone(), run.pass);
            self.out.push(Effect::SendPass {
                job: Box::new(job),
                pass,
                demo_out_of_paper: self.demo_out_of_paper,
                demo_duplex: self.demo_duplex,
            });
        } else {
            let (id, pass) = (run.job.id.clone(), run.pass);
            self.pass_ended(
                &id,
                pass,
                PassOutcome::Failed(PassError::Certificate(certificate)),
            );
        }
        true
    }

    // MARK: The Jobs tab

    /// Stops the job being printed; the printer keeps what it already took.
    pub fn cancel_running_job(&mut self) {
        self.revision += 1;
        if let Some(id) = self.run.as_ref().map(|r| r.job.id.clone()) {
            self.stop_job(&id);
        }
    }

    /// The Jobs tab's Cancel for a job still going.
    pub fn cancel_job(&mut self, id: &str) {
        self.revision += 1;
        if self.run.as_ref().is_some_and(|r| r.job.id == id) {
            self.stop_job(id);
        } else if self.manual.as_ref().is_some_and(|m| m.record_id == id) {
            self.cancel_manual_duplex();
        }
    }

    /// Until the printer has answered the cancel, the job says so instead of printing.
    fn stop_job(&mut self, id: &str) {
        if self.canceling {
            return;
        }
        // Cancel on a job waiting for the answer about a certificate is the answer no.
        if self
            .run
            .as_ref()
            .is_some_and(|r| r.awaiting_certificate.is_some())
        {
            if let Some(run) = self.run.as_mut() {
                run.cancel_requested = true;
            }
            self.certificate_request = None;
            self.certificate_printer = None;
            self.certificate_wait_ends(false);
            return;
        }
        let Some(run) = self.run.as_mut() else {
            return;
        };
        self.canceling = true;
        run.cancel_requested = true;
        let pass = run.pass;
        self.out.push(Effect::CancelPass {
            job_id: id.into(),
            pass,
        });
        if let Some(record) = self.jobs.iter().find(|r| r.id == id)
            && record.state != JobState::Canceled
        {
            let state = record.state;
            self.set_job(id, state, Some(text::CANCELING.into()));
        }
        self.status_override = Some(text::CANCELING.into());
    }

    /// The Jobs tab's Print again: the job is planned once more from what it was made of, with what is known of the
    /// printer now.
    pub fn print_again(&mut self, record_id: &str) {
        self.revision += 1;
        if self.is_busy || self.manual.is_some() {
            return;
        }
        let Some(again) = self
            .again
            .iter()
            .find(|(id, _)| id == record_id)
            .map(|(_, a)| a.clone())
        else {
            self.show_notice("Print again", text::TOO_OLD);
            return;
        };
        match again {
            Again::Documents(inputs) => self.print_documents(inputs),
            Again::Items(item) => self.print_items(item),
        }
    }

    /// Prints sides drawn from items alone as a job of their own.
    fn print_items(&mut self, item: ItemsJob) {
        self.clear_messages();
        let id = self.new_job_id();
        let job = items_job(id.clone(), &item);
        self.add_record(&job);
        self.keep_again(&id, Again::Items(item.clone()));
        let then = match item.kind {
            JobKind::CheckFront => Then::CheckFront,
            JobKind::CheckBack { .. } => Then::CheckBack,
            _ => Then::Items {
                announce: item.announce,
            },
        };
        self.start_pass(job, 0, then);
    }

    /// Why the troubleshooter's test page cannot be printed now, none when it can.
    pub fn test_page_block(&self) -> Option<&'static str> {
        if self.is_busy || self.manual.is_some() {
            return Some("Wait for the job to finish.");
        }
        match self.selected_printer() {
            Some(p) if p.route != PrinterRoute::Demo => None,
            _ => Some("Choose a printer first."),
        }
    }

    /// The test page goes straight to the printer in use.
    pub fn print_test_page(&mut self) {
        self.revision += 1;
        let Some(printer) = self.selected_printer().cloned() else {
            return;
        };
        if self.is_busy || self.manual.is_some() {
            return;
        }
        // The sheet is drawn from the paper and margins alone, so a test page is the same whatever else is set; the job
        // still carries every setting, so the platform picks the tray and paper type the user chose.
        let settings = item_settings(&self.settings);
        let jp = self.job_printer_of(Some(&printer), self.capabilities.as_ref());
        let area = JobContext {
            printer: jp.as_ref(),
            region: self.region.as_deref(),
        }
        .area(&settings, false);
        self.print_items(ItemsJob {
            name: "Test page".into(),
            printer,
            capabilities: self.capabilities.clone(),
            kind: JobKind::TestPage,
            settings: self.settings.clone(),
            area,
            announce: true,
        });
    }

    /// The job the plan stands for as it is now, for saving as a PDF instead of printing. It is made for the printer
    /// in use, or a stand-in file printer when none is, with one copy, and is not recorded in the Jobs tab. A two-sided
    /// job stays as fronts and backs in one pass, since the file is printed elsewhere. None when the page range is wrong.
    pub fn current_sheet_job(&mut self) -> Option<SheetJob> {
        self.revision += 1;
        self.job_plan.as_ref()?;
        if self.page_range_error().is_some() {
            return None;
        }
        let printer = self
            .selected_printer()
            .cloned()
            .unwrap_or_else(file_printer);
        let names: Vec<&str> = self
            .documents
            .iter()
            .map(|d| d.loaded.name.as_str())
            .collect();
        let mut settings = self.settings.clone();
        settings.copies = 1;
        let inputs = JobInputs {
            printer,
            capabilities: self.capabilities.clone(),
            settings,
            range: self.page_range_indexes(),
            name: text::job_name(&names),
            documents: self.documents.clone(),
        };
        let id = self.new_job_id();
        let mut job = self.sheet_job(&inputs, &id);
        if job.plan.manual_duplex {
            let mut all = DuplexPass {
                sides: Vec::new(),
                marked: Vec::new(),
            };
            for pass in std::mem::take(&mut job.plan.passes) {
                let offset = all.sides.len();
                all.marked.extend(pass.marked.iter().map(|i| i + offset));
                all.sides.extend(pass.sides);
            }
            job.plan.passes = vec![all];
            job.plan.manual_duplex = false;
        }
        Some(job)
    }

    // MARK: Two-sided by hand

    pub(crate) fn set_manual(&mut self, manual: Option<ManualRun>) {
        let before = self.manual.as_ref().map(|m| m.record_id.clone());
        self.manual = manual;
        self.update_card();
        if self.manual.as_ref().map(|m| m.record_id.clone()) != before {
            self.keep_backs();
        }
        if self.manual.is_none() {
            self.add_queued_files();
        }
    }

    fn set_step(&mut self, step: DuplexStep) {
        if let Some(run) = self.manual.as_mut() {
            run.step = step;
        }
        self.update_card();
    }

    fn update_card(&mut self) {
        self.card = self.manual.as_ref().map(|run| {
            let sheets = if run.step == DuplexStep::Reload {
                run.job.plan.passes[0].sides.len() * copies_of(&run.job)
            } else {
                1
            };
            let path = self.prefs_of(&run.job.printer.id).paper_path;
            let text = if run.step == DuplexStep::CheckAnswer {
                text::CHECK_QUESTION.to_string()
            } else {
                reload_instruction(sheets, &path)
            };
            DuplexCard {
                step: run.step,
                text,
                sheets,
            }
        });
    }

    pub fn duplex_title(&self) -> &'static str {
        match &self.manual {
            Some(run) if run.step == DuplexStep::Reload => text::LOAD_BACKS,
            _ => text::CHECK_TITLE,
        }
    }

    /// Keeps a two-sided job waiting for its backs on disk (the iPhone, where iOS may end the app meanwhile), and
    /// drops it once the job is over.
    fn keep_backs(&mut self) {
        if self.platform != AppPlatform::Ios {
            return;
        }
        let json = self.manual.as_ref().map(|run| {
            let inputs = &run.inputs;
            PendingBacks {
                printer_id: run.job.printer.id.clone(),
                settings: inputs.settings.clone(),
                range: inputs.range.clone(),
                page_selection: inputs.settings.page_selection,
                reverse_order: inputs.settings.reverse_order,
                paths: inputs.documents.iter().map(|d| d.path.clone()).collect(),
                turns: inputs
                    .documents
                    .iter()
                    .map(|d| d.loaded.turns.clone())
                    .collect(),
            }
            .to_json()
        });
        self.out.push(Effect::SavePendingBacks { json });
    }

    /// The user put the stack back: the backs go to the printer in the order the paper path asks for.
    pub fn print_backs(&mut self) {
        self.revision += 1;
        let Some(run) = &self.manual else {
            return;
        };
        if run.step != DuplexStep::Reload || self.is_busy {
            return;
        }
        let job = run.job.clone();
        self.clear_messages();
        self.start_pass(job, 1, Then::Backs);
    }

    /// Prints the check sheet's front, a big 1 with an arrow to its top edge.
    pub fn check_duplex(&mut self) {
        self.revision += 1;
        let Some(run) = &self.manual else {
            return;
        };
        if run.step != DuplexStep::Reload || self.is_busy {
            return;
        }
        let item = self.check_item(JobKind::CheckFront);
        self.print_items(item);
    }

    /// Prints the check sheet's back as a back is printed with the paper path assumed: turned when it says so.
    pub fn print_check_back(&mut self) {
        self.revision += 1;
        let Some(run) = &self.manual else {
            return;
        };
        if run.step != DuplexStep::CheckBack || self.is_busy {
            return;
        }
        let turned = self.prefs_of(&run.job.printer.id).paper_path.turn_backs;
        let item = self.check_item(JobKind::CheckBack { turned });
        self.print_items(item);
    }

    fn check_item(&self, kind: JobKind) -> ItemsJob {
        let run = self.manual.as_ref().expect("a check needs the card");
        ItemsJob {
            name: "Two-sided check".into(),
            printer: run.job.printer.clone(),
            capabilities: run.job.capabilities.clone(),
            kind,
            settings: run.job.settings.clone(),
            area: run.job.plan.plan.area,
            announce: false,
        }
    }

    /// The user's answer to the check: the paper path it teaches is kept for the printer and the backs are planned
    /// again with it. Both numbers on one side means the stack goes back the other way, so the card asks to check
    /// again.
    pub fn answer_duplex_check(&mut self, answer: DuplexCheckAnswer) {
        self.revision += 1;
        let Some(run) = self.manual.clone() else {
            return;
        };
        if run.step != DuplexStep::CheckAnswer {
            return;
        }
        let printer = run.job.printer.clone();
        let mut learnt: PrinterPrefs = self.prefs_of(&printer.id);
        learnt.paper_path = learn_paper_path(answer, learnt.paper_path);
        self.printer_prefs
            .insert(printer.id.clone(), learnt.clone());
        self.save_printer_prefs();

        let inputs = run.inputs.clone();
        let plan = self.plan_for(
            Some(&printer),
            run.job.capabilities.as_ref(),
            &inputs.documents,
            inputs.range.as_deref(),
            &inputs.settings,
            &learnt.paper_path,
        );
        if let Some(manual) = self.manual.as_mut() {
            manual.job.plan = plan;
        }
        self.set_step(DuplexStep::Reload);
        self.status_override = Some(self.duplex_title().into());
    }

    /// Gives up on the backs; the fronts stay printed.
    pub fn cancel_manual_duplex(&mut self) {
        self.revision += 1;
        let Some(run) = &self.manual else {
            return;
        };
        if self.is_busy {
            return;
        }
        let id = run.record_id.clone();
        self.set_manual(None);
        self.set_job(&id, JobState::Canceled, None);
        self.status_override = None;
    }
}

/// What a file is saved for when no printer is chosen: the paper rules of the settings, nothing to send it to.
fn file_printer() -> PrinterInfo {
    PrinterInfo {
        id: "pdf".into(),
        name: "PDF file".into(),
        model: None,
        address: None,
        route: PrinterRoute::Demo,
        ipp_endpoint: None,
        is_default: false,
        state: PrinterState::Idle,
        problems: Vec::new(),
        supplies: Vec::new(),
        queue: None,
    }
}
