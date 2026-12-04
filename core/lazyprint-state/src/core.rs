use crate::events::*;
use crate::text;
use crate::types::*;
use lazy_ipp::capabilities::Capabilities;
use lazy_ipp::endpoint::{Endpoint, Service};
use lazy_ipp::problems::Problem;
use lazyprint_jobs::{JobContext, JobPlan, JobPrinter, LoadedDocument, photos_only};
use lazyprint_layout::{PaperPath, Sides, clamp_copies, parse_page_range};
use lazyprint_settings::{
    AppPlatform, PresetNameCheck, PrintSettings, PrintTask, PrinterPrefs, TaskContext, TaskPrinter,
    UserPreset, apply_preset, apply_task, check_preset_name, find_preset, make_preset,
    preset_matches, same_name, task_availability,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

/// What the app starts from: the files it keeps and what the system says about itself.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Startup {
    pub platform: Option<AppPlatform>,
    /// A two-letter region code, which decides the usual paper.
    pub region: Option<String>,
    pub settings_json: Option<String>,
    pub printers_json: Option<String>,
    pub presets_json: Option<String>,
    pub pending_backs_json: Option<String>,
    pub lazy_scan_installed: bool,
}

/// Where a batch of files is: the files, and what came back for each.
pub(crate) struct Batch {
    /// The paper the files were asked to be laid out on; text documents are on it until laid out again.
    pub paper: lazyprint_layout::LayoutSize,
    pub paths: Vec<String>,
    pub also_not_added: Vec<(String, String)>,
    pub results: Vec<Option<Result<Loaded, LoadError>>>,
    pub requests: Vec<u64>,
}

pub(crate) enum LoadPurpose {
    Batch(usize),
    Unlock(String, lazyprint_layout::LayoutSize),
    Restore(usize),
}

/// Paths, and the (path, name) pairs of files whose names were given.
pub(crate) type QueuedFiles = (Vec<String>, Vec<(String, String)>);

pub(crate) struct Restore {
    pub paper: lazyprint_layout::LayoutSize,
    pub saved: crate::pending::PendingBacks,
    pub results: Vec<Option<Result<Loaded, LoadError>>>,
    pub paths: Vec<String>,
    pub waiting_for_printer: bool,
    pub started_wait: bool,
}

pub(crate) struct ReadBatch {
    /// The printers still to answer, with the request each was asked in.
    pub pending: HashMap<String, (u64, Endpoint)>,
    pub answers: Vec<(String, Endpoint, AddressCheck)>,
    pub review: Option<String>,
    pub status: bool,
}

pub struct Core {
    pub(crate) platform: AppPlatform,
    pub(crate) region: Option<String>,
    pub(crate) is_first_run: bool,
    pub(crate) settings: PrintSettings,
    pub(crate) printer_prefs: BTreeMap<String, PrinterPrefs>,
    pub(crate) task: Option<PrintTask>,
    pub(crate) user_presets: Vec<UserPreset>,
    pub(crate) applied_preset: Option<String>,
    pub(crate) lazy_scan_installed: bool,
    pub(crate) sides_picked_blind: Option<Sides>,

    pub(crate) documents: Vec<Document>,
    pub(crate) page_range: String,
    pub(crate) last_valid_range: Option<Vec<usize>>,
    pub(crate) job_plan: Option<JobPlan>,
    pub(crate) preview_side: usize,
    pub(crate) adding_external: u32,
    pub(crate) queued_files: Vec<QueuedFiles>,
    pub(crate) batches: VecDeque<Batch>,
    pub(crate) active_batch: Option<Batch>,
    pub(crate) loads: HashMap<u64, LoadPurpose>,
    pub(crate) locked_files: Vec<String>,
    pub(crate) password_request: Option<PasswordRequest>,
    pub(crate) restore: Option<Restore>,
    pub(crate) pending_backs: Option<crate::pending::PendingBacks>,

    pub(crate) printers: Vec<PrinterInfo>,
    pub(crate) capabilities: Option<Capabilities>,
    pub(crate) queues: Vec<SystemQueue>,
    pub(crate) network_services: Vec<Service>,
    pub(crate) caps_by_id: HashMap<String, Capabilities>,
    pub(crate) caps_asked: HashSet<String>,
    pub(crate) caps_loading: HashSet<String>,
    /// Text documents asked to be laid out again, and the paper each was asked for.
    pub(crate) relays: HashMap<u64, lazyprint_layout::LayoutSize>,
    /// Every printer that has been listed since the app started.
    pub(crate) seen_printers: HashSet<String>,
    pub(crate) ipp_reads: HashMap<String, AddressCheck>,
    pub(crate) printers_read: bool,
    pub(crate) printer_search_over: bool,
    pub(crate) refreshing: bool,
    pub(crate) refresh_again: bool,
    pub(crate) status_reading: bool,
    pub(crate) reads: Vec<ReadBatch>,
    pub(crate) demo_duplex: bool,
    pub(crate) demo_out_of_paper: bool,
    pub(crate) certificate_request: Option<CertificateRequest>,
    pub(crate) certificate_printer: Option<PrinterInfo>,

    pub(crate) jobs: Vec<JobRecord>,
    pub(crate) error: Option<AppError>,
    pub(crate) errors_shown: u32,
    pub(crate) sent_message: Option<String>,
    pub(crate) status_override: Option<String>,
    pub(crate) is_busy: bool,
    pub(crate) can_cancel_job: bool,
    pub(crate) card: Option<DuplexCard>,
    pub(crate) run: Option<crate::jobs::Run>,
    pub(crate) manual: Option<crate::jobs::ManualRun>,
    pub(crate) again: Vec<(String, crate::jobs::Again)>,
    pub(crate) canceling: bool,
    pub(crate) sides_done: usize,

    pub(crate) next_id: u64,
    pub(crate) revision: u64,
    pub(crate) out: Vec<Effect>,
}

/// Everything a view shows, as of now.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Snapshot {
    pub revision: u64,
    pub printers: Vec<PrinterInfo>,
    pub selected_printer: Option<String>,
    pub capabilities: Option<Capabilities>,
    #[serde(with = "lazyprint_settings::whole")]
    pub settings: PrintSettings,
    pub task: Option<PrintTask>,
    pub current_task: Option<PrintTask>,
    pub user_presets: Vec<UserPreset>,
    pub applied_preset: Option<String>,
    pub documents: Vec<Document>,
    pub page_range: String,
    pub page_range_error: Option<String>,
    #[serde(skip)]
    pub job_plan: Option<JobPlan>,
    pub preview_side: usize,
    pub duplex_card: Option<DuplexCard>,
    pub jobs: Vec<JobRecord>,
    pub error: Option<AppError>,
    pub sent_message: Option<String>,
    pub certificate_request: Option<CertificateRequest>,
    pub password_request: Option<PasswordRequest>,
    pub is_busy: bool,
    pub is_adding_files: bool,
    pub can_cancel_job: bool,
    pub print_label: String,
    pub print_disabled_reason: Option<String>,
    pub status: String,
    pub status_accessible: String,
}

pub(crate) fn file_name(path: &str) -> String {
    path.rsplit(['/', '\\']).next().unwrap_or(path).to_string()
}

impl Core {
    pub fn new(startup: Startup) -> Core {
        let platform = startup.platform.unwrap_or(AppPlatform::Mac);
        let saved = startup
            .settings_json
            .as_deref()
            .and_then(|t| PrintSettings::from_json(t).ok());
        let is_first_run = saved.is_none();
        let initial = saved.unwrap_or_else(|| {
            apply_task(
                PrintTask::Document,
                &PrintSettings::default(),
                TaskPrinter::default(),
            )
        });
        let printer_prefs = startup
            .printers_json
            .as_deref()
            .and_then(|t| PrinterPrefs::map_from_json(t).ok())
            .unwrap_or_default();
        let user_presets = startup
            .presets_json
            .as_deref()
            .and_then(|t| lazyprint_settings::presets_from_json(t).ok())
            .unwrap_or_default();
        let task = PrintTask::parse(initial.task_id.as_deref()).filter(|t| {
            !matches!(
                t,
                PrintTask::TestPage | PrintTask::ScanAndPrint | PrintTask::FromPhone
            )
        });
        let mut core = Core {
            platform,
            region: startup.region,
            is_first_run,
            sides_picked_blind: is_first_run.then_some(initial.sides),
            settings: initial,
            printer_prefs,
            task,
            user_presets,
            applied_preset: None,
            lazy_scan_installed: startup.lazy_scan_installed,
            documents: Vec::new(),
            page_range: String::new(),
            last_valid_range: None,
            job_plan: None,
            preview_side: 0,
            adding_external: 0,
            queued_files: Vec::new(),
            batches: VecDeque::new(),
            active_batch: None,
            loads: HashMap::new(),
            locked_files: Vec::new(),
            password_request: None,
            restore: None,
            pending_backs: None,
            printers: Vec::new(),
            capabilities: None,
            queues: Vec::new(),
            network_services: Vec::new(),
            caps_by_id: HashMap::new(),
            caps_asked: HashSet::new(),
            caps_loading: HashSet::new(),
            relays: HashMap::new(),
            seen_printers: HashSet::new(),
            ipp_reads: HashMap::new(),
            printers_read: false,
            printer_search_over: false,
            refreshing: false,
            refresh_again: false,
            status_reading: false,
            reads: Vec::new(),
            demo_duplex: true,
            demo_out_of_paper: false,
            certificate_request: None,
            certificate_printer: None,
            jobs: Vec::new(),
            error: None,
            errors_shown: 0,
            sent_message: None,
            status_override: None,
            is_busy: false,
            can_cancel_job: true,
            card: None,
            run: None,
            manual: None,
            again: Vec::new(),
            canceling: false,
            sides_done: 0,
            next_id: 1,
            revision: 0,
            out: Vec::new(),
        };
        if core.settings.printer_id.is_some() {
            core.out.push(Effect::StartTimer {
                timer: Timer::SearchOver,
                millis: 15_000,
            });
        }
        if let Some(json) = startup.pending_backs_json {
            core.restore_from(&json);
        }
        core
    }

    /// The effects asked for since the last call, in order.
    pub fn take_effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.out)
    }

    /// Takes what the platform reports.
    pub fn handle(&mut self, event: Event) {
        self.revision += 1;
        match event {
            Event::QueuesRead(queues) => self.queues_read(Some(queues)),
            Event::QueuesFailed => self.queues_read(None),
            Event::CapabilitiesRead {
                printer_id,
                capabilities,
            } => self.capabilities_read(&printer_id, capabilities),
            Event::NetworkServices(services) => self.network_changed(services),
            Event::NetworkRead {
                request,
                printer_id,
                check,
            } => self.network_read(request, &printer_id, Some(check)),
            Event::NetworkFailed {
                request,
                printer_id,
            } => self.network_read(request, &printer_id, None),
            Event::FileLoaded { request, result } => self.file_loaded(request, result),
            Event::Relaid {
                document,
                paper,
                loaded,
            } => self.relaid(document, paper, Some(loaded)),
            Event::RelayFailed { document, paper } => self.relaid(document, paper, None),
            Event::PassProgress {
                job_id,
                pass,
                status,
            } => self.progress(&job_id, pass, status),
            Event::PassEnded {
                job_id,
                pass,
                outcome,
            } => self.pass_ended(&job_id, pass, outcome),
            Event::BackgroundExpired { job_id } => self.background_expired(&job_id),
            Event::Timer(timer) => match timer {
                Timer::NextPassword => self.ask_next_password(),
                Timer::SearchOver => self.printer_search_over = true,
                Timer::RestoreGiveUp => self.finish_restore(true),
            },
        }
    }

    pub(crate) fn new_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    // MARK: Reading

    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            revision: self.revision,
            printers: self.printers.clone(),
            selected_printer: self.selected_printer().map(|p| p.id.clone()),
            capabilities: self.capabilities.clone(),
            settings: self.settings.clone(),
            task: self.task,
            current_task: self.current_task(),
            user_presets: self.user_presets.clone(),
            applied_preset: self.applied_preset.clone(),
            documents: self.documents.clone(),
            page_range: self.page_range.clone(),
            page_range_error: self.page_range_error(),
            job_plan: self.job_plan.clone(),
            preview_side: self.preview_side,
            duplex_card: self.card.clone(),
            jobs: self.jobs.clone(),
            error: self.error.clone(),
            sent_message: self.sent_message.clone(),
            certificate_request: self.certificate_request.clone(),
            password_request: self.password_request.clone(),
            is_busy: self.is_busy,
            is_adding_files: self.is_adding_files(),
            can_cancel_job: self.can_cancel_job,
            print_label: self.print_label(),
            print_disabled_reason: self.print_disabled_reason(),
            status: self.status(),
            status_accessible: self.status_message(),
        }
    }

    pub fn settings(&self) -> &PrintSettings {
        &self.settings
    }
    pub fn printers(&self) -> &[PrinterInfo] {
        &self.printers
    }
    pub fn capabilities(&self) -> Option<&Capabilities> {
        self.capabilities.as_ref()
    }
    pub fn task(&self) -> Option<PrintTask> {
        self.task
    }
    /// Whether Lazy Scan is installed is looked for after the app starts, since the look can take a while.
    pub fn set_lazy_scan_installed(&mut self, installed: bool) {
        self.revision += 1;
        self.lazy_scan_installed = installed;
    }
    pub fn is_first_run(&self) -> bool {
        self.is_first_run
    }
    pub fn user_presets(&self) -> &[UserPreset] {
        &self.user_presets
    }
    pub fn applied_preset(&self) -> Option<&str> {
        self.applied_preset.as_deref()
    }
    pub fn documents(&self) -> &[Document] {
        &self.documents
    }
    pub fn page_range(&self) -> &str {
        &self.page_range
    }
    pub fn job_plan(&self) -> Option<&JobPlan> {
        self.job_plan.as_ref()
    }
    pub fn preview_side(&self) -> usize {
        self.preview_side
    }
    pub fn jobs(&self) -> &[JobRecord] {
        &self.jobs
    }
    pub fn error(&self) -> Option<&AppError> {
        self.error.as_ref()
    }
    pub fn errors_shown(&self) -> u32 {
        self.errors_shown
    }
    pub fn sent_message(&self) -> Option<&str> {
        self.sent_message.as_deref()
    }
    pub fn certificate_request(&self) -> Option<&CertificateRequest> {
        self.certificate_request.as_ref()
    }
    pub fn password_request(&self) -> Option<&PasswordRequest> {
        self.password_request.as_ref()
    }
    pub fn is_busy(&self) -> bool {
        self.is_busy
    }
    pub fn can_cancel_job(&self) -> bool {
        self.can_cancel_job
    }
    pub fn duplex_card(&self) -> Option<&DuplexCard> {
        self.card.as_ref()
    }
    pub fn has_backs_waiting(&self) -> bool {
        self.manual.is_some()
    }
    pub fn is_adding_files(&self) -> bool {
        self.adding_external > 0
            || self.active_batch.is_some()
            || !self.batches.is_empty()
            || !self.relays.is_empty()
    }
    pub fn page_count(&self) -> usize {
        self.documents.iter().map(|d| d.loaded.pages.len()).sum()
    }
    pub fn photos_only(&self) -> bool {
        let loaded: Vec<LoadedDocument> = self.documents.iter().map(|d| d.loaded.clone()).collect();
        photos_only(&loaded)
    }

    /// What was said of the page range typed, when it cannot be used.
    pub fn page_range_error(&self) -> Option<String> {
        let text = self.page_range.trim();
        if text.is_empty() || self.page_count() == 0 {
            return None;
        }
        parse_page_range(text, self.page_count()).err()
    }

    pub(crate) fn page_range_indexes(&self) -> Option<Vec<usize>> {
        let text = self.page_range.trim();
        if text.is_empty() {
            return None;
        }
        parse_page_range(text, self.page_count()).ok()
    }

    // MARK: Messages

    pub(crate) fn clear_messages(&mut self) {
        self.error = None;
        self.sent_message = None;
    }

    fn put_error(&mut self, error: AppError) {
        self.error = Some(error);
        self.errors_shown += 1;
    }

    pub(crate) fn show_notice(&mut self, title: &str, message: &str) {
        self.clear_messages();
        self.put_error(AppError {
            title: title.into(),
            detail: message.into(),
            problem: None,
            suggests_troubleshooter: false,
            is_notice: true,
        });
    }

    pub(crate) fn show_failure(
        &mut self,
        title: &str,
        message: &str,
        problem: Option<Problem>,
        failure: bool,
        offer_troubleshooter: bool,
    ) {
        self.clear_messages();
        let suggests = failure && (offer_troubleshooter || problem.is_some());
        let title = problem
            .as_ref()
            .map_or(title.to_string(), |p| p.title.clone());
        self.put_error(AppError {
            title,
            detail: message.into(),
            problem,
            suggests_troubleshooter: suggests,
            is_notice: false,
        });
    }

    /// A notice in the bar from outside the core. `keep_sent` leaves the success bar showing, for a notice that is not
    /// about the job.
    pub fn notice(&mut self, title: &str, message: &str, keep_sent: bool) {
        self.revision += 1;
        let sent = self.sent_message.clone();
        self.show_notice(title, message);
        if keep_sent {
            self.sent_message = sent;
        }
    }

    /// An error bar for a failure that is not about a printer.
    pub fn show_error(&mut self, title: &str, message: &str) {
        self.revision += 1;
        self.show_failure(title, message, None, false, false);
    }

    /// What the error says, if one was shown since `count` errors had been.
    pub fn error_detail_since(&self, count: u32) -> Option<&str> {
        if self.errors_shown == count {
            None
        } else {
            self.error.as_ref().map(|e| e.detail.as_str())
        }
    }

    pub fn dismiss_error(&mut self) {
        self.revision += 1;
        self.error = None;
    }

    pub fn dismiss_sent(&mut self) {
        self.revision += 1;
        self.sent_message = None;
    }

    // MARK: Status line

    pub fn status_message(&self) -> String {
        if self.is_adding_files() && !self.is_busy {
            return text::OPENING_FILES.into();
        }
        if let Some(over) = &self.status_override {
            return over.clone();
        }
        if let Some(missing) = self.missing_printer_message() {
            return missing;
        }
        if let Some(task) = self.current_task() {
            return text::ready(lazyprint_settings::task_definition(task).title);
        }
        if let Some(printer) = self.selected_printer() {
            return printer.name.clone();
        }
        if self.printers_read {
            text::NO_PRINTER_MESSAGE.into()
        } else {
            text::LOOKING_FOR_PRINTERS.into()
        }
    }

    /// The status line's short form: "Ready for a task" names the printer, the rest as long as it is short.
    pub fn status(&self) -> String {
        crate::status::short(
            &self.status_message(),
            self.selected_printer().map(|p| p.name.as_str()),
        )
    }

    // MARK: Settings

    /// Replaces the settings the way the window does when an option changes: the copies are kept in range, the words
    /// about the last job go, what the printer in use should remember is kept, the plan is made again and the file is
    /// written shortly.
    pub fn set_settings(&mut self, mut settings: PrintSettings) {
        self.revision += 1;
        settings.copies = clamp_copies(settings.copies);
        self.settings = settings;
        if !self.is_busy && self.manual.is_none() {
            self.status_override = None;
            self.sent_message = None;
        }
        if let Some(chosen) = self.sides_picked_blind
            && self.settings.sides != chosen
        {
            self.sides_picked_blind = None;
        }
        self.remember_for_printer();
        self.out.push(Effect::SaveSettings {
            json: settings_json(&self.settings),
            debounced: true,
        });
        self.replan();
    }

    /// The app may end: what is not saved yet is written now.
    pub fn flush_settings(&mut self) {
        self.revision += 1;
        self.out.push(Effect::SaveSettings {
            json: settings_json(&self.settings),
            debounced: false,
        });
    }

    // MARK: Tasks

    fn task_printer(&self) -> TaskPrinter<'_> {
        match &self.capabilities {
            Some(caps) => TaskPrinter {
                two_sided_long_edge: caps
                    .sides_supported
                    .iter()
                    .any(|s| s == "two-sided-long-edge"),
                media_types: &caps.media_type_supported,
            },
            None => TaskPrinter::default(),
        }
    }

    pub fn task_availability(&self, task: PrintTask) -> Result<(), &'static str> {
        task_availability(
            task,
            TaskContext {
                has_printer: self.selected_printer().is_some(),
                lazy_scan_installed: self.lazy_scan_installed,
            },
        )
    }

    /// The task whose options the settings still have.
    pub fn current_task(&self) -> Option<PrintTask> {
        let task = self.task?;
        let applied = apply_task(task, &self.settings, self.task_printer());
        PrintSettings::same_in_use(&applied, &self.settings).then_some(task)
    }

    pub fn start_task(&mut self, task: PrintTask) {
        self.revision += 1;
        if self.task_availability(task).is_err() {
            return;
        }
        self.status_override = None;
        match task {
            PrintTask::ScanAndPrint => self.out.push(Effect::OpenLazyScan),
            PrintTask::FromPhone => {}
            PrintTask::TestPage => {
                self.clear_messages();
                self.print_test_page();
            }
            _ => {
                self.clear_messages();
                self.task = Some(task);
                self.applied_preset = None;
                let next = apply_task(task, &self.settings, self.task_printer());
                self.set_settings(next);
                self.sides_picked_blind = (task == PrintTask::Document
                    && self.capabilities.is_none())
                .then_some(self.settings.sides);
            }
        }
    }

    /// Leaves the task; the settings stay.
    pub fn clear_task(&mut self) {
        self.revision += 1;
        self.task = None;
        self.sides_picked_blind = None;
        let mut next = self.settings.clone();
        next.task_id = None;
        self.set_settings(next);
    }

    pub(crate) fn choose_sides_again(&mut self) {
        if self.sides_picked_blind.is_none() {
            return;
        }
        let sides = apply_task(PrintTask::Document, &self.settings, self.task_printer()).sides;
        self.sides_picked_blind = Some(sides);
        if self.settings.sides != sides {
            let mut next = self.settings.clone();
            next.sides = sides;
            self.set_settings(next);
        }
    }

    // MARK: Presets

    pub fn is_current(&self, preset: &UserPreset) -> bool {
        self.applied_preset
            .as_deref()
            .is_some_and(|a| same_name(a, &preset.name))
            && preset_matches(preset, &self.settings)
    }

    fn save_presets(&mut self) {
        let json = serde_json::to_string_pretty(&self.user_presets).unwrap_or_default();
        self.out.push(Effect::SavePresets { json });
    }

    pub fn save_preset(&mut self, name: &str, replace: bool) -> PresetNameCheck {
        self.revision += 1;
        let check = check_preset_name(Some(name), &self.user_presets, None);
        if !(check == PresetNameCheck::Ok || (check == PresetNameCheck::Exists && replace)) {
            return check;
        }
        let preset = make_preset(name, &self.settings);
        match self
            .user_presets
            .iter()
            .position(|p| same_name(&p.name, &preset.name))
        {
            Some(at) => self.user_presets[at] = preset.clone(),
            None => self.user_presets.push(preset.clone()),
        }
        self.save_presets();
        self.applied_preset = Some(preset.name);
        self.task = None;
        let mut next = self.settings.clone();
        next.task_id = None;
        self.set_settings(next);
        PresetNameCheck::Ok
    }

    pub fn apply_preset(&mut self, name: &str) {
        self.revision += 1;
        let Some(preset) = find_preset(&self.user_presets, name).cloned() else {
            return;
        };
        self.clear_messages();
        self.task = None;
        self.sides_picked_blind = None;
        self.applied_preset = Some(preset.name.clone());
        let next = apply_preset(&preset, &self.settings);
        self.set_settings(next);
    }

    pub fn rename_preset(&mut self, name: &str, new_name: &str) -> PresetNameCheck {
        self.revision += 1;
        let Some(at) = self
            .user_presets
            .iter()
            .position(|p| same_name(&p.name, name))
        else {
            return PresetNameCheck::Ok;
        };
        let check = check_preset_name(Some(new_name), &self.user_presets, Some(name));
        if check != PresetNameCheck::Ok {
            return check;
        }
        let was_applied = self
            .applied_preset
            .as_deref()
            .is_some_and(|a| same_name(a, name));
        self.user_presets[at].name = new_name.trim().to_string();
        self.save_presets();
        if was_applied {
            self.applied_preset = Some(self.user_presets[at].name.clone());
        }
        PresetNameCheck::Ok
    }

    pub fn delete_preset(&mut self, name: &str) {
        self.revision += 1;
        self.user_presets.retain(|p| !same_name(&p.name, name));
        self.save_presets();
        if self
            .applied_preset
            .as_deref()
            .is_some_and(|a| same_name(a, name))
        {
            self.applied_preset = None;
        }
    }

    // MARK: Plan

    pub(crate) fn prefs_of(&self, printer_id: &str) -> PrinterPrefs {
        self.printer_prefs
            .get(printer_id)
            .cloned()
            .unwrap_or_default()
    }

    pub fn selected_prefs(&self) -> PrinterPrefs {
        self.selected_printer()
            .map(|p| self.prefs_of(&p.id))
            .unwrap_or_default()
    }

    pub(crate) fn job_printer_of(
        &self,
        printer: Option<&PrinterInfo>,
        caps: Option<&Capabilities>,
    ) -> Option<JobPrinter> {
        let caps = caps?;
        let borderless = !(self.platform == AppPlatform::Ios
            && printer.is_some_and(|p| p.route == PrinterRoute::System));
        Some(JobPrinter {
            documents_borderless: borderless,
            media: caps.media.clone(),
            sides_supported: caps.sides_supported.clone(),
            copies_upper: caps.copies_supported.1,
            multiple_document_handling: caps.multiple_document_handling_supported.clone(),
            media_types: caps.media_type_supported.clone(),
            media_sources: caps.media_source_supported.clone(),
            color_modes: caps.print_color_modes_supported.clone(),
            media_col_supported: caps.media_col_supported.clone(),
            print_scaling_supported: caps.print_scaling_supported.clone(),
            print_quality_supported: caps.print_quality_supported.clone(),
        })
    }

    pub(crate) fn plan_for(
        &self,
        printer: Option<&PrinterInfo>,
        caps: Option<&Capabilities>,
        documents: &[Document],
        range: Option<&[usize]>,
        settings: &PrintSettings,
        path: &PaperPath,
    ) -> JobPlan {
        let jp = self.job_printer_of(printer, caps);
        let ctx = JobContext {
            printer: jp.as_ref(),
            region: self.region.as_deref(),
        };
        let loaded: Vec<LoadedDocument> = documents.iter().map(|d| d.loaded.clone()).collect();
        ctx.plan(&loaded, range, settings, path)
    }

    pub(crate) fn sheet_of(&self, paper_id: &str) -> lazyprint_layout::LayoutSize {
        let selected = self.selected_printer();
        let jp = self.job_printer_of(selected, self.capabilities.as_ref());
        JobContext {
            printer: jp.as_ref(),
            region: self.region.as_deref(),
        }
        .sheet(paper_id)
    }

    pub(crate) fn replan(&mut self) {
        self.relay_text();
        self.job_plan = self.compute_plan();
        let sides = self.job_plan.as_ref().map_or(0, |p| p.plan.side_count());
        if self.preview_side >= sides {
            self.preview_side = sides.saturating_sub(1);
        }
    }

    /// Text documents that are not on the chosen paper are asked to be laid out on it. A document asked about
    /// stays as it is until the answer for the paper now chosen comes; an older answer is dropped.
    fn relay_text(&mut self) {
        let paper = self.sheet_of(&self.settings.paper_id.clone());
        let ids: Vec<u64> = self.documents.iter().map(|d| d.id).collect();
        self.relays.retain(|id, _| ids.contains(id));
        let mut asks = Vec::new();
        for document in &self.documents {
            let Some(on) = document.laid_on else {
                continue;
            };
            if on == paper {
                self.relays.remove(&document.id);
            } else if self.relays.get(&document.id) != Some(&paper) {
                self.relays.insert(document.id, paper);
                asks.push(Effect::Relay {
                    document: document.id,
                    path: document.path.clone(),
                    paper,
                });
            }
        }
        self.out.extend(asks);
    }

    fn compute_plan(&mut self) -> Option<JobPlan> {
        if self.documents.is_empty() {
            self.last_valid_range = None;
            return None;
        }
        let mut range = self.page_range_indexes();
        if range.is_none() && !self.page_range.trim().is_empty() {
            // Half-typed: the preview stays on the last range that parsed, and only the field shows the problem.
            range = self.last_valid_range.clone();
        } else {
            self.last_valid_range = range.clone();
        }
        let printer = self.selected_printer().cloned();
        let path = self.selected_prefs().paper_path;
        Some(self.plan_for(
            printer.as_ref(),
            self.capabilities.as_ref(),
            &self.documents,
            range.as_deref(),
            &self.settings,
            &path,
        ))
    }

    pub fn set_page_range(&mut self, text: &str) {
        self.revision += 1;
        self.page_range = text.into();
        self.replan();
    }

    pub fn set_preview_side(&mut self, side: usize) {
        self.revision += 1;
        self.preview_side = side;
    }
}

pub(crate) fn settings_json(settings: &PrintSettings) -> String {
    serde_json::to_string_pretty(settings).unwrap_or_default()
}
