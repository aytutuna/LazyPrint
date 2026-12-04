use lazy_ipp::address::PrinterAddress;
use lazy_ipp::capabilities::Capabilities;
use lazy_ipp::endpoint::Endpoint;
use lazy_ipp::problems::{Problem, describe};
use lazy_ipp::trust::CertificateError;
use lazyprint_jobs::{JobPlan, JobState, LoadedDocument};
use lazyprint_layout::{LayoutInsets, LayoutSize, PrintableArea, SheetPlan};
use lazyprint_settings::PrintSettings;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PrinterRoute {
    System,
    Ipp,
    Demo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PrinterState {
    Unknown,
    Idle,
    Printing,
    Stopped,
    Offline,
}

/// One ink or toner supply; `level` is a percent, none when the printer does not say.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Supply {
    pub name: String,
    pub color: Option<String>,
    pub level: Option<i32>,
    pub is_low: bool,
}

/// What the system says about a queue, kept apart from what IPP says.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueStatus {
    pub state: PrinterState,
    pub problems: Vec<Problem>,
}

/// One physical printer as the app lists it. The id is stable across runs: "system:" and the queue's name, "ipp:" and
/// the printer's UUID for a network printer without a queue, "demo" for the demo printer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PrinterInfo {
    pub id: String,
    pub name: String,
    pub model: Option<String>,
    pub address: Option<String>,
    pub route: PrinterRoute,
    pub ipp_endpoint: Option<Endpoint>,
    pub is_default: bool,
    pub state: PrinterState,
    pub problems: Vec<Problem>,
    pub supplies: Vec<Supply>,
    pub queue: Option<QueueStatus>,
}

pub const DEMO_ID: &str = "demo";
pub const DEMO_NAME: &str = "Demo Printer";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum QueueState {
    Paused,
    Error,
    Offline,
    PaperOut,
    PaperJam,
    DoorOpen,
    TonerLow,
    NoToner,
    Busy,
    UserIntervention,
}

/// A print queue the system has set up.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SystemQueue {
    pub name: String,
    pub model: Option<String>,
    pub port: Option<String>,
    pub is_default: bool,
    pub is_virtual: bool,
    pub states: Vec<QueueState>,
    pub uuid: Option<String>,
}

impl SystemQueue {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.into(),
            model: None,
            port: None,
            is_default: false,
            is_virtual: false,
            states: Vec::new(),
            uuid: None,
        }
    }
}

pub(crate) fn queue_problems(states: &[QueueState]) -> Vec<Problem> {
    if states.contains(&QueueState::Offline) {
        return describe(&[], None, false);
    }
    let reasons: Vec<String> = states
        .iter()
        .filter_map(|s| {
            Some(match s {
                QueueState::Paused => "paused",
                QueueState::Error | QueueState::UserIntervention => "other-error",
                QueueState::PaperOut => "media-empty-error",
                QueueState::PaperJam => "media-jam-error",
                QueueState::DoorOpen => "door-open-error",
                QueueState::NoToner => "toner-empty-error",
                QueueState::TonerLow => "toner-low-warning",
                QueueState::Offline | QueueState::Busy => return None,
            })
        })
        .map(String::from)
        .collect();
    describe(&reasons, None, true)
}

/// What a network printer answered at one address.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AddressCheck {
    pub address: PrinterAddress,
    pub capabilities: Option<Capabilities>,
    pub certificate: Option<CertificateError>,
    pub error: Option<String>,
}

/// A certificate the user is asked about.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CertificateRequest {
    pub certificate: CertificateError,
    pub name: String,
    pub device_uuid: Option<String>,
}

/// An error or a notice for the bar above the content.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppError {
    pub title: String,
    pub detail: String,
    pub problem: Option<Problem>,
    pub suggests_troubleshooter: bool,
    pub is_notice: bool,
}

/// A locked PDF the alert asks the password of.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PasswordRequest {
    pub name: String,
    pub wrong: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DuplexStep {
    /// The fronts are printed; the stack goes back in the tray.
    Reload,
    /// The check sheet's front is printed.
    CheckBack,
    /// Both sides of the check sheet are printed; the user says how the arrows point.
    CheckAnswer,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DuplexCard {
    pub step: DuplexStep,
    pub text: String,
    pub sheets: usize,
}

/// A line of the Jobs tab.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobRecord {
    pub id: String,
    pub name: String,
    pub printer_name: String,
    pub sheets: usize,
    pub copies: i32,
    pub state: JobState,
    pub detail: Option<String>,
}

/// A document in the job: the file's path and its pages as the loader read them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Document {
    pub id: u64,
    pub path: String,
    pub loaded: LoadedDocument,
    /// Text documents are laid out on the chosen paper; the paper this one is laid out on.
    pub laid_on: Option<LayoutSize>,
}

/// What a pass prints.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", content = "c")]
pub enum JobKind {
    Documents,
    TestPage,
    /// The two-sided check sheet's front.
    CheckFront,
    /// Its back; `turned` when the paper path turns backs.
    CheckBack {
        turned: bool,
    },
}

/// A job as the platform prints it: the plan decides the sides, the kind says where they come from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SheetJob {
    pub id: String,
    pub name: String,
    pub kind: JobKind,
    pub printer: PrinterInfo,
    pub capabilities: Option<Capabilities>,
    #[serde(with = "lazyprint_settings::whole")]
    pub settings: PrintSettings,
    /// Not sent across the FFI; the platform plans again.
    #[serde(skip, default = "no_plan")]
    pub plan: JobPlan,
    /// The pages the plan was made for (0-based, counted along all documents); none is every page. The platform needs
    /// it to plan again.
    #[serde(default)]
    pub range: Option<Vec<usize>>,
    pub documents: Vec<Document>,
}

/// How a job is going, as its printer tells it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobStatus {
    pub state: JobState,
    pub sides_done: usize,
    pub detail: Option<String>,
    /// False once the printer has the job and Cancel could no longer take it back.
    pub cancelable: bool,
}

impl JobStatus {
    pub fn new(state: JobState, sides_done: usize) -> Self {
        Self {
            state,
            sides_done,
            detail: None,
            cancelable: true,
        }
    }
}

/// What goes wrong when printing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", content = "c")]
pub enum PrintError {
    BadResponse,
    Unreachable { name: String, reason: String },
    LostContact { name: String },
    Refused { status: u16, detail: String },
    NeedsDriver,
    Busy,
    CertificateChanged,
    NeedsSignIn,
    BadRaster,
    Unreadable(String),
    NoPrinter,
}

impl PrintError {
    pub fn message(&self) -> String {
        match self {
            Self::BadResponse => "The printer's answer could not be read".into(),
            Self::Unreachable { name, reason } => format!("Can't reach {name}: {reason}"),
            Self::LostContact { .. } => crate::text::LOST_CONTACT_MESSAGE.into(),
            Self::Refused { status, detail } if detail.is_empty() => {
                format!("The printer refused the job (0x{status:04X})")
            }
            Self::Refused { detail, .. } => detail.clone(),
            Self::NeedsDriver => "This printer needs its driver".into(),
            Self::Busy => "The printer is busy".into(),
            Self::CertificateChanged => "The printer's certificate has changed".into(),
            Self::NeedsSignIn => {
                "This printer asks for a sign-in, which Lazy Print can't do yet".into()
            }
            Self::BadRaster => "A page could not be prepared for the printer".into(),
            Self::Unreadable(sentence) => sentence.clone(),
            Self::NoPrinter => crate::text::NO_PRINTER_MESSAGE.into(),
        }
    }
}

/// Why a pass did not finish.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", content = "c")]
pub enum PassError {
    Print(PrintError),
    /// A condition the user can fix ("Out of paper").
    Problem(Problem),
    /// A certificate the printer presented that the user may trust.
    Certificate(CertificateError),
    Other(String),
}

/// How a pass ended.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[allow(clippy::large_enum_variant)]
#[serde(tag = "t", content = "c")]
pub enum PassOutcome {
    Done,
    Canceled,
    Failed(PassError),
}

/// Why a file did not load.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", content = "c")]
pub enum LoadError {
    Locked,
    Unreadable(String),
}

/// What the loader made of a file; `relayable` is a text document the core asks to be laid out again on other paper.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Loaded {
    pub document: LoadedDocument,
    pub relayable: bool,
}

fn no_plan() -> JobPlan {
    JobPlan {
        plan: SheetPlan {
            area: PrintableArea {
                paper: LayoutSize::default(),
                margins: LayoutInsets::default(),
            },
            sheets: Vec::new(),
            duplex: false,
            warnings: Vec::new(),
            printed_scale: 100,
        },
        manual_duplex: false,
        passes: Vec::new(),
        copies_in_job: 1,
        notes: Vec::new(),
    }
}
