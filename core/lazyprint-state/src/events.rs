use crate::types::*;
use lazy_ipp::address::PrinterAddress;
use lazy_ipp::capabilities::Capabilities;
use lazy_ipp::endpoint::{Endpoint, Service};
use lazy_ipp::trust::CertificateError;
use lazyprint_layout::LayoutSize;
use serde::{Deserialize, Serialize};

/// Timers the core asks the platform to run; when one runs out the platform sends `Event::Timer`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Timer {
    /// The alert about a left-out file has gone, so the next password may be asked.
    NextPassword,
    /// The saved printer has had its time to be found (iPhone).
    SearchOver,
    /// Backs waiting from the last run give up waiting for their printer.
    RestoreGiveUp,
}

/// What the core asks of the platform. Every effect that reads something (queues, capabilities, a network printer, a
/// file, a text layout) must be answered, with its failure event when it cannot be done: the core waits for the answer
/// and, for some reads, does not ask again until it comes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", content = "c")]
pub enum Effect {
    /// Read the system's print queues; answered by `QueuesRead`, or `QueuesFailed` to keep the last list.
    ReadQueues,
    /// Read what a system queue can do; answered by `CapabilitiesRead`, with none when it gave no answer.
    ReadCapabilities {
        printer_id: String,
        queue: String,
    },
    /// Start looking for network printers; answered by `NetworkServices` now and whenever the list changes.
    StartNetwork,
    /// Ask a network printer how it is; answered by `NetworkRead` or `NetworkFailed` with the same request.
    ReadNetwork {
        request: u64,
        printer_id: String,
        endpoint: Endpoint,
    },
    /// A printer that did not connect may have a new address.
    ResolveAgain {
        endpoint: Endpoint,
    },
    /// Pin a certificate the user trusts.
    TrustCertificate {
        certificate: CertificateError,
        device_uuid: Option<String>,
        name: String,
    },
    /// Open a file; answered by `FileLoaded`. Text is laid out on `paper`.
    LoadFile {
        request: u64,
        path: String,
        password: Option<String>,
        paper: LayoutSize,
    },
    /// Lay a text document out again on other paper; answered by `Relaid` or `RelayFailed`.
    Relay {
        document: u64,
        path: String,
        paper: LayoutSize,
    },
    /// Print one pass of a job; answered by any number of `PassProgress` and one `PassEnded`, all with the same job
    /// and pass. The demo printer's switches go with it, for the platform's demo printer.
    SendPass {
        job: Box<SheetJob>,
        pass: usize,
        demo_out_of_paper: bool,
        demo_duplex: bool,
    },
    /// Stop a pass; it ends with `PassEnded`.
    CancelPass {
        job_id: String,
        pass: usize,
    },
    /// Ask the system for background time while a pass runs; it may say time is up with `BackgroundExpired`.
    BeginBackground {
        job_id: String,
    },
    EndBackground {
        job_id: String,
    },
    /// settings.json; `debounced` ones wait for the edits to pause, the others are written at once.
    SaveSettings {
        json: String,
        debounced: bool,
    },
    SavePresets {
        json: String,
    },
    SavePrinterPrefs {
        json: String,
    },
    /// The two-sided job waiting for its backs, kept on disk; none clears it.
    SavePendingBacks {
        json: Option<String>,
    },
    StartTimer {
        timer: Timer,
        millis: u64,
    },
    OpenLazyScan,
}

/// What the platform tells the core.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[allow(clippy::large_enum_variant)]
#[serde(tag = "t", content = "c")]
pub enum Event {
    QueuesRead(Vec<SystemQueue>),
    /// The queues could not be read; the last list stays.
    QueuesFailed,
    CapabilitiesRead {
        printer_id: String,
        capabilities: Option<Capabilities>,
    },
    NetworkServices(Vec<Service>),
    NetworkRead {
        request: u64,
        printer_id: String,
        check: AddressCheck,
    },
    /// The read could not be done at all, as if the printer had not answered.
    NetworkFailed {
        request: u64,
        printer_id: String,
    },
    FileLoaded {
        request: u64,
        result: Result<Loaded, LoadError>,
    },
    /// The text document laid out on `paper`.
    Relaid {
        document: u64,
        paper: LayoutSize,
        loaded: Loaded,
    },
    RelayFailed {
        document: u64,
        paper: LayoutSize,
    },
    PassProgress {
        job_id: String,
        pass: usize,
        status: JobStatus,
    },
    PassEnded {
        job_id: String,
        pass: usize,
        outcome: PassOutcome,
    },
    BackgroundExpired {
        job_id: String,
    },
    Timer(Timer),
}

/// The platform's side: does the work an effect asks for and says at once what came back, if anything. A real app
/// does the slow ones in the background and sends the events later instead.
pub trait Platform {
    fn perform(&mut self, effect: Effect) -> Vec<Event>;
}

/// The address and capabilities a network printer answered with, for tests and platforms that build one by hand.
pub fn answer(address: PrinterAddress, capabilities: Option<Capabilities>) -> AddressCheck {
    AddressCheck {
        address,
        capabilities,
        certificate: None,
        error: None,
    }
}
