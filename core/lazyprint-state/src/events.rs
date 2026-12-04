use crate::types::*;
use lazy_ipp::address::PrinterAddress;
use lazy_ipp::capabilities::Capabilities;
use lazy_ipp::endpoint::{Endpoint, Service};
use lazy_ipp::trust::CertificateError;
use lazyprint_layout::LayoutSize;

/// Timers the core asks the platform to run; when one runs out the platform sends `Event::Timer`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Timer {
    /// The alert about a left-out file has gone, so the next password may be asked.
    NextPassword,
    /// The saved printer has had its time to be found (iPhone).
    SearchOver,
    /// Backs waiting from the last run give up waiting for their printer.
    RestoreGiveUp,
}

/// What the core asks of the platform. Each effect that has an answer is answered with an `Event`.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// Read the system's print queues; answered by `QueuesRead`.
    ReadQueues,
    /// Read what a system queue can do; answered by `CapabilitiesRead`.
    ReadCapabilities {
        printer_id: String,
        queue: String,
    },
    /// Start looking for network printers; answered by `NetworkServices` now and whenever the list changes.
    StartNetwork,
    /// Ask a network printer how it is; answered by `NetworkRead`.
    ReadNetwork {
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
    /// Lay a text document out again on other paper; answered by `Relaid`.
    Relay {
        document: u64,
        path: String,
        paper: LayoutSize,
    },
    /// Print one pass of a job; answered by any number of `PassProgress` and one `PassEnded`.
    SendPass {
        job: Box<SheetJob>,
        pass: usize,
    },
    /// Stop a pass; it ends with `PassEnded`.
    CancelPass {
        job_id: String,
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
#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant)]
pub enum Event {
    QueuesRead(Vec<SystemQueue>),
    CapabilitiesRead {
        printer_id: String,
        capabilities: Option<Capabilities>,
    },
    NetworkServices(Vec<Service>),
    NetworkRead {
        printer_id: String,
        check: AddressCheck,
    },
    FileLoaded {
        request: u64,
        result: Result<Loaded, LoadError>,
    },
    Relaid {
        document: u64,
        loaded: Loaded,
    },
    PassProgress {
        job_id: String,
        status: JobStatus,
    },
    PassEnded {
        job_id: String,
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
