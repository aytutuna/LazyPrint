//! A pretend system for the seam tests: queues, capabilities, files and a printer that records what it is sent.
#![allow(dead_code)]

use lazy_ipp::address::PrinterAddress;
use lazy_ipp::capabilities::Capabilities;
use lazy_ipp::endpoint::Service;
use lazy_ipp::problems::Problem;
use lazyprint_jobs::{DocumentKind, JobState, LoadedDocument};
use lazyprint_layout::LayoutSize;
use lazyprint_settings::AppPlatform;
use lazyprint_state::*;
use std::collections::HashMap;

pub const LETTER: LayoutSize = LayoutSize {
    width: 612.0,
    height: 792.0,
};

#[derive(Clone)]
pub enum FileSpec {
    Pdf(usize),
    #[allow(dead_code)]
    Text,
    Locked(&'static str),
    Bad,
}

#[derive(Default)]
pub struct World {
    pub queues: Vec<SystemQueue>,
    pub capable: HashMap<String, Capabilities>,
    pub files: HashMap<String, FileSpec>,
    pub hold_passes: bool,
    pub reports: Vec<JobStatus>,
    pub failure: Option<PassError>,
    pub passes: Vec<(SheetJob, usize)>,
    pub queue_reads: usize,
    pub capability_reads: usize,
    pub begun: Vec<String>,
    pub ended: Vec<String>,
    pub cancels: Vec<String>,
    pub saved_settings: usize,
    pub saved_backs: Vec<Option<String>>,
    pub opened_scan: bool,
    pub trusted: usize,
    pub effects: Vec<Effect>,
    pub saved_prefs: Option<String>,
    pub services: Vec<Service>,
    pub net_answers: HashMap<String, AddressCheck>,
    pub saved_settings_json: Option<String>,
    pub saved_presets: Option<String>,
    /// The demo flags each pass was sent with.
    pub demo_flags: Vec<(bool, bool)>,
    pub queues_fail: bool,
    pub net_fail: bool,
    pub hold_loads: bool,
    pub held_loads: Vec<Effect>,
    pub hold_relays: bool,
    pub relay_fail: bool,
    pub relays: Vec<(u64, LayoutSize)>,
    pub net_requests: usize,
}

pub fn pdf_pages(name: &str, pages: usize) -> LoadedDocument {
    LoadedDocument::new(
        name,
        DocumentKind::Pdf { encrypted: false },
        vec![LETTER; pages],
    )
}

pub fn relaid(document: u64, path: &str, paper: LayoutSize, fail: bool) -> Event {
    if fail {
        return Event::RelayFailed { document, paper };
    }
    Event::Relaid {
        document,
        paper,
        loaded: Loaded {
            document: LoadedDocument::new(
                &file_name(path),
                DocumentKind::Pdf { encrypted: false },
                vec![paper; 8],
            ),
            relayable: true,
        },
    }
}

fn file_name(path: &str) -> String {
    path.rsplit(['/', '\\']).next().unwrap_or(path).to_string()
}

impl World {
    fn load(&self, path: &str, password: Option<&str>, paper: LayoutSize) -> Event2 {
        let name = file_name(path);
        match self.files.get(path) {
            Some(FileSpec::Pdf(n)) => Event2::Ok(Loaded {
                document: pdf_pages(&name, *n),
                relayable: false,
            }),
            Some(FileSpec::Text) => Event2::Ok(Loaded {
                document: LoadedDocument::new(
                    &name,
                    DocumentKind::Pdf { encrypted: false },
                    vec![paper; 4],
                ),
                relayable: true,
            }),
            Some(FileSpec::Locked(secret)) => {
                if password == Some(*secret) {
                    Event2::Ok(Loaded {
                        document: pdf_pages(&name, 1),
                        relayable: false,
                    })
                } else {
                    Event2::Err(LoadError::Locked)
                }
            }
            _ => Event2::Err(LoadError::Unreadable(
                "It is not a file Lazy Print opens.".into(),
            )),
        }
    }
}

impl World {
    pub fn answer_load(&self, effect: &Effect) -> Event {
        let Effect::LoadFile {
            request,
            path,
            password,
            paper,
        } = effect
        else {
            panic!("not a load");
        };
        let result = match self.load(path, password.as_deref(), *paper) {
            Event2::Ok(l) => Ok(l),
            Event2::Err(e) => Err(e),
        };
        Event::FileLoaded {
            request: *request,
            result,
        }
    }
}

enum Event2 {
    Ok(Loaded),
    Err(LoadError),
}

impl Platform for World {
    fn perform(&mut self, effect: Effect) -> Vec<Event> {
        self.effects.push(effect.clone());
        match effect {
            Effect::ReadQueues => {
                self.queue_reads += 1;
                if self.queues_fail {
                    vec![Event::QueuesFailed]
                } else {
                    vec![Event::QueuesRead(self.queues.clone())]
                }
            }
            Effect::ReadCapabilities { printer_id, queue } => {
                self.capability_reads += 1;
                vec![Event::CapabilitiesRead {
                    printer_id,
                    capabilities: self.capable.get(&queue).cloned(),
                }]
            }
            Effect::LoadFile { .. } => {
                if self.hold_loads {
                    self.held_loads.push(effect);
                    return Vec::new();
                }
                vec![self.answer_load(&effect)]
            }
            Effect::Relay {
                document,
                path,
                paper,
            } => {
                self.relays.push((document, paper));
                if self.hold_relays {
                    return Vec::new();
                }
                vec![relaid(document, &path, paper, self.relay_fail)]
            }
            Effect::SendPass {
                job,
                pass,
                demo_out_of_paper,
                demo_duplex,
            } => {
                self.demo_flags.push((demo_out_of_paper, demo_duplex));
                self.passes.push(((*job).clone(), pass));
                if self.hold_passes {
                    return Vec::new();
                }
                let id = job.id.clone();
                let mut events: Vec<Event> = self
                    .reports
                    .iter()
                    .map(|s| Event::PassProgress {
                        job_id: id.clone(),
                        pass,
                        status: s.clone(),
                    })
                    .collect();
                let demo_stops = job.printer.route == PrinterRoute::Demo && demo_out_of_paper;
                events.push(Event::PassEnded {
                    job_id: id,
                    pass,
                    outcome: match (&self.failure, demo_stops) {
                        (Some(e), _) => PassOutcome::Failed(e.clone()),
                        (None, true) => PassOutcome::Failed(PassError::Problem(Problem {
                            title: "Out of paper".into(),
                            advice: "Add paper to the Demo Printer, then print again.".into(),
                            is_error: true,
                        })),
                        (None, false) => PassOutcome::Done,
                    },
                });
                events
            }
            Effect::CancelPass { job_id, .. } => {
                self.cancels.push(job_id);
                Vec::new()
            }
            Effect::BeginBackground { job_id } => {
                self.begun.push(job_id);
                Vec::new()
            }
            Effect::EndBackground { job_id } => {
                self.ended.push(job_id);
                Vec::new()
            }
            Effect::StartNetwork => vec![Event::NetworkServices(self.services.clone())],
            Effect::ReadNetwork {
                request,
                printer_id,
                endpoint,
            } => {
                self.net_requests += 1;
                if self.net_fail {
                    return vec![Event::NetworkFailed {
                        request,
                        printer_id,
                    }];
                }
                let check = self
                    .net_answers
                    .get(&endpoint.name)
                    .cloned()
                    .unwrap_or_else(|| AddressCheck {
                        address: endpoint.addresses[0].clone(),
                        capabilities: None,
                        certificate: None,
                        error: Some("it did not answer in time".into()),
                    });
                vec![Event::NetworkRead {
                    request,
                    printer_id,
                    check,
                }]
            }
            Effect::SavePresets { json } => {
                self.saved_presets = Some(json);
                Vec::new()
            }
            Effect::SaveSettings { json, .. } => {
                self.saved_settings += 1;
                self.saved_settings_json = Some(json);
                Vec::new()
            }
            Effect::SavePrinterPrefs { json } => {
                self.saved_prefs = Some(json);
                Vec::new()
            }
            Effect::SavePendingBacks { json } => {
                self.saved_backs.push(json);
                Vec::new()
            }
            Effect::OpenLazyScan => {
                self.opened_scan = true;
                Vec::new()
            }
            Effect::TrustCertificate { .. } => {
                self.trusted += 1;
                Vec::new()
            }
            _ => Vec::new(),
        }
    }
}

pub struct Rig {
    pub core: Core,
    pub world: World,
}

pub fn queue(name: &str, is_default: bool, states: &[QueueState]) -> SystemQueue {
    SystemQueue {
        name: name.into(),
        model: Some("Driver".into()),
        port: Some("IP_192.168.1.20".into()),
        is_default,
        is_virtual: false,
        states: states.to_vec(),
        uuid: None,
    }
}

pub fn capabilities(duplex: bool) -> Capabilities {
    Capabilities {
        sides_supported: if duplex {
            vec!["one-sided".into(), "two-sided-long-edge".into()]
        } else {
            vec!["one-sided".into()]
        },
        print_color_modes_supported: vec!["color".into(), "monochrome".into()],
        copies_supported: (1, 99),
        ..Capabilities::default()
    }
}

impl Rig {
    /// A first run: the app starts in the document task.
    pub fn new() -> Rig {
        Rig::with(AppPlatform::Mac, Startup::default())
    }

    /// A first run that has left its task, as most tests want.
    pub fn quiet() -> Rig {
        Rig::quiet_with(AppPlatform::Mac, Startup::default())
    }

    pub fn with(platform: AppPlatform, mut startup: Startup) -> Rig {
        startup.platform = Some(platform);
        startup.region = Some("US".into());
        let mut rig = Rig {
            core: Core::new(startup),
            world: World::default(),
        };
        rig.settle();
        rig
    }

    pub fn quiet_with(platform: AppPlatform, startup: Startup) -> Rig {
        let mut rig = Rig::with(platform, startup);
        rig.core.clear_task();
        rig.settle();
        rig
    }

    /// The app ended and started again on the files it kept.
    pub fn restart(&mut self, platform: AppPlatform) {
        self.restart_with(platform, Startup::default());
    }

    pub fn restart_with(&mut self, platform: AppPlatform, mut startup: Startup) {
        startup.platform = Some(platform);
        startup.region = Some("US".into());
        startup.pending_backs_json = self.world.saved_backs.last().cloned().flatten();
        startup.printers_json = self.world.saved_prefs.clone();
        startup.settings_json = self.world.saved_settings_json.clone();
        startup.presets_json = self.world.saved_presets.clone();
        self.core = Core::new(startup);
        self.settle();
    }

    pub fn settle(&mut self) {
        drive(&mut self.core, &mut self.world);
    }

    pub fn act(&mut self, f: impl FnOnce(&mut Core)) {
        f(&mut self.core);
        self.settle();
    }

    pub fn with_queue(&mut self, name: &str, is_default: bool, duplex: bool) {
        self.world.queues.push(queue(name, is_default, &[]));
        self.world.capable.insert(name.into(), capabilities(duplex));
    }

    pub fn refresh(&mut self) {
        self.act(|c| c.refresh_printers());
    }

    pub fn add(&mut self, files: &[(&str, FileSpec)]) {
        for (path, spec) in files {
            self.world.files.insert((*path).into(), spec.clone());
        }
        let paths = files.iter().map(|(p, _)| (*p).to_string()).collect();
        self.act(|c| c.add_files(paths, Vec::new()));
    }

    /// A queue that prints both sides, chosen, with `pages` letter pages added.
    pub fn printing(pages: usize) -> Rig {
        let mut rig = Rig::quiet();
        rig.with_queue("Test Printer", true, true);
        rig.refresh();
        rig.add(&[("a.pdf", FileSpec::Pdf(pages))]);
        rig
    }

    /// A queue that prints one side only, with three pages and two-sided asked for: two sheets by hand.
    pub fn manual() -> Rig {
        let mut rig = Rig::quiet();
        rig.with_queue("Test Printer", true, false);
        rig.refresh();
        let mut settings = rig.core.settings().clone();
        settings.paper_id = "letter".into();
        settings.sides = lazyprint_layout::Sides::LongEdge;
        rig.act(|c| c.set_settings(settings));
        rig.add(&[("a.pdf", FileSpec::Pdf(3))]);
        rig
    }

    pub fn demo() -> Rig {
        let mut rig = Rig::quiet();
        rig.refresh();
        rig.act(|c| c.select_printer("demo"));
        rig
    }

    pub fn edit(&mut self, f: impl FnOnce(&mut lazyprint_settings::PrintSettings)) {
        let mut settings = self.core.settings().clone();
        f(&mut settings);
        self.act(|c| c.set_settings(settings));
    }

    pub fn last_job(&self) -> &SheetJob {
        &self.world.passes.last().expect("a pass was sent").0
    }

    pub fn pass_index(&self) -> usize {
        self.world.passes.last().expect("a pass was sent").1
    }

    pub fn job_id(&self) -> String {
        self.last_job().id.clone()
    }

    /// The printer's report about the running pass, as the platform would send it.
    pub fn report(&mut self, state: JobState, sides_done: usize) {
        let id = self.job_id();
        let pass = self.pass_index();
        self.core.handle(Event::PassProgress {
            job_id: id,
            pass,
            status: JobStatus::new(state, sides_done),
        });
        self.settle();
    }

    pub fn end_pass(&mut self, outcome: PassOutcome) {
        let id = self.job_id();
        let pass = self.pass_index();
        self.core.handle(Event::PassEnded {
            job_id: id,
            pass,
            outcome,
        });
        self.settle();
    }
}

pub const HP_UUID: &str = "4509a320-00a0-008f-00b6-00e0b36a5c50";

pub fn network_service(name: &str, addresses: &[&str]) -> Service {
    Service {
        instance_name: name.into(),
        secure: false,
        host_name: None,
        addresses: addresses.iter().map(|a| (*a).to_string()).collect(),
        port: 631,
        text_attributes: vec![
            "rp=ipp/print".into(),
            format!("ty={name}"),
            format!("UUID={HP_UUID}"),
        ],
    }
}

pub fn address(text: &str) -> PrinterAddress {
    PrinterAddress::parse(text).expect("an address")
}

pub fn certificate(
    verdict: lazy_ipp::trust::Verdict,
    name: &str,
) -> lazy_ipp::trust::CertificateError {
    lazy_ipp::trust::CertificateError {
        verdict,
        device_name: name.into(),
        device_uuid: None,
        authority: "192.168.1.30:631".into(),
        fingerprint: "cd".repeat(32),
        previous: None,
        subject: format!("CN={name}"),
    }
}
