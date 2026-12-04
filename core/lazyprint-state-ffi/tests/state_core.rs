use lazy_ipp::capabilities::Capabilities;
use lazyprint_jobs::{DocumentKind, LoadedDocument};
use lazyprint_layout::LayoutSize;
use lazyprint_state::{Effect, Event, LoadError, Loaded, PassOutcome, SystemQueue};
use lazyprint_state_ffi::{StateCore, StateError};
use serde_json::{Value, json};

const LETTER: LayoutSize = LayoutSize {
    width: 612.0,
    height: 792.0,
};

fn start() -> std::sync::Arc<StateCore> {
    StateCore::new(r#"{"platform": "Windows", "region": "US"}"#.into()).unwrap()
}

fn pdf(pages: usize) -> Loaded {
    Loaded {
        document: LoadedDocument::new(
            "a.pdf",
            DocumentKind::Pdf { encrypted: false },
            vec![LETTER; pages],
        ),
        relayable: false,
    }
}

fn send(core: &StateCore, event: Event) {
    core.handle(serde_json::to_string(&event).unwrap()).unwrap();
}

/// Answers the effects the way a system with one queue and one one-page PDF would, until nothing is left; returns what
/// was asked, in order.
fn settle(core: &StateCore) -> Vec<Effect> {
    let mut asked = Vec::new();
    loop {
        let effects: Vec<Effect> = serde_json::from_str(&core.take_effects().unwrap()).unwrap();
        if effects.is_empty() {
            return asked;
        }
        for effect in effects {
            match &effect {
                Effect::ReadQueues => {
                    let mut queue = SystemQueue::new("Office");
                    queue.is_default = true;
                    send(core, Event::QueuesRead(vec![queue]));
                }
                Effect::ReadCapabilities { printer_id, .. } => send(
                    core,
                    Event::CapabilitiesRead {
                        printer_id: printer_id.clone(),
                        capabilities: Some(Capabilities {
                            sides_supported: vec!["one-sided".into()],
                            copies_supported: (1, 99),
                            ..Capabilities::default()
                        }),
                    },
                ),
                Effect::LoadFile { request, path, .. } => send(
                    core,
                    Event::FileLoaded {
                        request: *request,
                        result: if path == "a.pdf" {
                            Ok(pdf(1))
                        } else {
                            Err(LoadError::Unreadable("Not a file Lazy Print opens.".into()))
                        },
                    },
                ),
                Effect::SendPass { job, pass, .. } => send(
                    core,
                    Event::PassEnded {
                        job_id: job.id.clone(),
                        pass: *pass,
                        outcome: PassOutcome::Done,
                    },
                ),
                _ => {}
            }
            asked.push(effect);
        }
    }
}

fn snapshot(core: &StateCore) -> Value {
    serde_json::from_str(&core.snapshot().unwrap()).unwrap()
}

#[test]
fn a_startup_that_is_not_json_is_refused() {
    let Err(StateError::Invalid { .. }) = StateCore::new("{".into()) else {
        panic!("refused");
    };
    assert!(StateCore::new("{}".into()).is_ok());
}

#[test]
fn an_event_that_is_not_an_event_is_refused() {
    let core = start();
    for text in ["", "{}", r#"{"t":"NoSuchEvent"}"#, r#"{"t":"QueuesRead"}"#] {
        let Err(StateError::Invalid { .. }) = core.handle(text.into()) else {
            panic!("{text} refused");
        };
    }
}

#[test]
fn refreshing_asks_for_the_queues_as_json() {
    let core = start();
    settle(&core);
    core.refresh_printers().unwrap();
    let text = core.take_effects().unwrap();
    let effects: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(effects, json!([{"t": "ReadQueues"}]));
    assert_eq!(core.take_effects().unwrap(), "[]");
}

#[test]
fn a_page_prints_through_the_effects_and_events() {
    let core = start();
    core.clear_task().unwrap();
    core.refresh_printers().unwrap();
    settle(&core);
    core.select_printer("demo".into()).unwrap();
    settle(&core);
    core.add_files(vec!["a.pdf".into()], vec![], vec![])
        .unwrap();
    let asked = settle(&core);
    assert!(asked.iter().any(|e| matches!(e, Effect::LoadFile { .. })));
    assert!(core.can_print().unwrap());
    assert_eq!(core.page_count().unwrap(), 1);
    assert_eq!(core.print_label().unwrap(), "Print 1 sheet");

    core.print().unwrap();
    let asked = settle(&core);
    let sent: Vec<_> = asked
        .iter()
        .filter_map(|e| match e {
            Effect::SendPass { job, pass, .. } => Some((job.printer.id.clone(), *pass)),
            _ => None,
        })
        .collect();
    assert_eq!(sent, [("demo".to_string(), 0)]);

    let snapshot = snapshot(&core);
    assert_eq!(snapshot["jobs"][0]["state"], "Done");
    assert_eq!(snapshot["jobs"][0]["name"], "a.pdf");
    assert_eq!(snapshot["is_busy"], false);
    assert!(snapshot["sent_message"].is_string());
    assert_eq!(snapshot["selected_printer"], "demo");
}

#[test]
fn a_file_that_cannot_be_read_shows_an_error() {
    let core = start();
    core.add_files(vec!["b.txt".into()], vec![], vec![])
        .unwrap();
    settle(&core);
    let snapshot = snapshot(&core);
    assert!(snapshot["error"].is_object());
    assert_eq!(snapshot["documents"], json!([]));
    core.dismiss_error().unwrap();
    assert!(self::snapshot(&core)["error"].is_null());
}

#[test]
fn the_pairs_must_line_up() {
    let core = start();
    let Err(StateError::Invalid { .. }) = core.add_files(vec![], vec!["x".into()], vec![]) else {
        panic!("refused");
    };
    let Err(StateError::Invalid { .. }) = core.report_not_added(vec![], vec!["why".into()]) else {
        panic!("refused");
    };
    core.report_not_added(vec!["x.doc".into()], vec!["not a PDF".into()])
        .unwrap();
    assert!(snapshot(&core)["error"].is_object());
}

#[test]
fn settings_go_in_as_the_settings_file_and_come_out_in_the_snapshot() {
    let core = start();
    core.set_settings(r#"{"sides": "longEdge", "scale": 80, "paperId": "letter"}"#.into())
        .unwrap();
    let settings = snapshot(&core)["settings"].clone();
    assert_eq!(settings["sides"], "longEdge");
    assert_eq!(settings["scale"], 80);
    assert_eq!(settings["copies"], 1);
    core.set_settings(
        r#"{"copies": 3, "pageSelection": "odd", "reverseOrder": true, "scale": 80}"#.into(),
    )
    .unwrap();
    let settings = snapshot(&core)["settings"].clone();
    assert_eq!(settings["copies"], 3);
    assert_eq!(settings["pageSelection"], "odd");
    assert_eq!(settings["reverseOrder"], true);
    let Err(StateError::Invalid { .. }) = core.set_settings("[1]".into()) else {
        panic!("refused");
    };
}

#[test]
fn presets_are_saved_checked_and_applied_by_name() {
    let core = start();
    core.clear_task().unwrap();
    assert_eq!(core.save_preset("Mine".into(), false).unwrap(), "Ok");
    assert_eq!(core.save_preset("Mine".into(), false).unwrap(), "Exists");
    assert_eq!(core.save_preset(" ".into(), false).unwrap(), "Empty");
    assert_eq!(
        core.save_preset("Booklet".into(), false).unwrap(),
        "BuiltIn"
    );
    assert!(core.is_current("Mine".into()).unwrap());
    assert!(!core.is_current("Nobody".into()).unwrap());
    assert_eq!(snapshot(&core)["user_presets"][0]["name"], "Mine");
    assert_eq!(
        core.rename_preset("Mine".into(), "Other".into()).unwrap(),
        "Ok"
    );
    core.delete_preset("Other".into()).unwrap();
    assert_eq!(snapshot(&core)["user_presets"], json!([]));
}

#[test]
fn a_preset_id_must_be_one_the_core_knows() {
    let core = start();
    let Err(StateError::Invalid { .. }) = core.start_task("nope".into()) else {
        panic!("refused");
    };
    core.start_task("twoSided".into()).unwrap();
    assert_eq!(snapshot(&core)["task"], "twoSided");
    assert!(core.task_availability("document".into()).unwrap().is_none());
    assert!(core.task_availability("testPage".into()).unwrap().is_some());
}

#[test]
fn a_duplex_answer_is_a_name() {
    let core = start();
    core.answer_duplex_check("SameEdge".into()).unwrap();
    let Err(StateError::Invalid { .. }) = core.answer_duplex_check("Sideways".into()) else {
        panic!("refused");
    };
}

#[test]
fn a_network_printer_is_selected_by_its_address() {
    let core = start();
    let address =
        json!({"secure": false, "host": "192.168.1.30", "port": 631, "resource_path": "ipp/print"});
    core.select_added(address.to_string()).unwrap();
    let Err(StateError::Invalid { .. }) = core.select_added("{}".into()) else {
        panic!("refused");
    };
}

#[test]
fn there_is_no_sheet_job_without_a_plan() {
    let core = start();
    assert_eq!(core.current_sheet_job().unwrap(), None);
}

#[test]
fn the_sheet_job_is_json_once_a_page_is_added() {
    let core = start();
    core.clear_task().unwrap();
    core.refresh_printers().unwrap();
    core.add_files(vec!["a.pdf".into()], vec![], vec![])
        .unwrap();
    settle(&core);
    let job: Value = serde_json::from_str(&core.current_sheet_job().unwrap().unwrap()).unwrap();
    assert_eq!(job["kind"], json!({"t": "Documents"}));
    assert_eq!(job["documents"][0]["path"], "a.pdf");
    assert!(job.get("plan").is_none());
}

#[test]
fn capabilities_are_read_from_an_ipp_response() {
    let text = parse_fixture();
    let caps: Value = serde_json::from_str(&text).unwrap();
    assert!(caps["name"].is_string());
    let Err(StateError::Invalid { .. }) = lazyprint_state_ffi::parse_capabilities(vec![9, 9])
    else {
        panic!("refused");
    };
}

fn parse_fixture() -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../testdata/ipp/printers")
        .read_dir()
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|e| e == "bin"))
        .expect("a captured printer answer");
    lazyprint_state_ffi::parse_capabilities(std::fs::read(path).unwrap()).unwrap()
}
