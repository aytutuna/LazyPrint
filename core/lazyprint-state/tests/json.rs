//! The events, effects and snapshot as JSON text, which is how a platform binding carries them.

mod common;

use common::*;
use lazy_ipp::problems::Problem;
use lazy_ipp::trust::Verdict;
use lazyprint_state::*;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

/// Writes `value`, reads it back and writes that again; the two texts must agree. Returns the JSON.
fn round_trip<T: Serialize + DeserializeOwned>(value: &T) -> Value {
    let first = serde_json::to_value(value).unwrap();
    let back: T = serde_json::from_value(first.clone()).unwrap();
    assert_eq!(serde_json::to_value(&back).unwrap(), first);
    first
}

#[test]
fn queues_read_carries_its_queues() {
    let event = Event::QueuesRead(vec![queue("Office", true, &[QueueState::PaperOut])]);
    let json = round_trip(&event);
    assert_eq!(json["t"], "QueuesRead");
    assert_eq!(json["c"][0]["name"], "Office");
    assert_eq!(json["c"][0]["states"], json!(["PaperOut"]));
    assert_eq!(json["c"][0]["model"], "Driver");
    assert!(json["c"][0]["uuid"].is_null());
    println!("{json}");
}

#[test]
fn unit_variants_are_only_their_tag() {
    assert_eq!(
        round_trip(&Event::QueuesFailed),
        json!({"t": "QueuesFailed"})
    );
    assert_eq!(round_trip(&Effect::ReadQueues), json!({"t": "ReadQueues"}));
    assert_eq!(
        round_trip(&Event::Timer(Timer::SearchOver)),
        json!({"t": "Timer", "c": "SearchOver"})
    );
}

#[test]
fn capabilities_read_keeps_the_whole_answer() {
    let event = Event::CapabilitiesRead {
        printer_id: "system:Office".into(),
        capabilities: Some(capabilities(true)),
    };
    let json = round_trip(&event);
    assert_eq!(json["c"]["printer_id"], "system:Office");
    let caps = &json["c"]["capabilities"];
    assert_eq!(caps["copies_supported"], json!([1, 99]));
    assert_eq!(
        caps["sides_supported"],
        json!(["one-sided", "two-sided-long-edge"])
    );
    assert_eq!(caps["state"], "Idle");
    assert!(caps["media"]["custom_paper"].is_null());
    println!("{json}");

    let none = Event::CapabilitiesRead {
        printer_id: "system:Office".into(),
        capabilities: None,
    };
    assert!(round_trip(&none)["c"]["capabilities"].is_null());
}

#[test]
fn network_read_carries_a_certificate() {
    let check = AddressCheck {
        address: address("ipps://192.168.1.30:631"),
        capabilities: Some(capabilities(false)),
        certificate: Some(certificate(Verdict::Unknown, "HP")),
        error: None,
    };
    let event = Event::NetworkRead {
        request: 7,
        printer_id: "ipp:abc".into(),
        check,
    };
    let json = round_trip(&event);
    let check = &json["c"]["check"];
    assert_eq!(json["c"]["request"], 7);
    assert_eq!(check["address"]["host"], "192.168.1.30");
    assert_eq!(check["address"]["secure"], true);
    assert_eq!(check["certificate"]["verdict"], "Unknown");
    assert_eq!(check["certificate"]["authority"], "192.168.1.30:631");
    assert!(check["certificate"]["previous"].is_null());
    println!("{json}");
}

#[test]
fn a_loaded_file_and_a_refusal() {
    let loaded = Event::FileLoaded {
        request: 3,
        result: Ok(Loaded {
            document: pdf_pages("a.pdf", 2),
            relayable: false,
        }),
    };
    let json = round_trip(&loaded);
    assert_eq!(json["c"]["result"]["Ok"]["document"]["name"], "a.pdf");
    assert_eq!(
        json["c"]["result"]["Ok"]["document"]["kind"],
        json!({"t": "Pdf", "c": {"encrypted": false}})
    );
    assert_eq!(
        json["c"]["result"]["Ok"]["document"]["pages"][0],
        json!({"width": 612.0, "height": 792.0})
    );
    println!("{json}");

    for error in [LoadError::Locked, LoadError::Unreadable("Not a PDF".into())] {
        let json = round_trip(&Event::FileLoaded {
            request: 4,
            result: Err(error),
        });
        println!("{json}");
        assert!(json["c"]["result"]["Err"].is_object());
    }
    let locked = round_trip(&Event::FileLoaded {
        request: 4,
        result: Err(LoadError::Locked),
    });
    assert_eq!(locked["c"]["result"]["Err"], json!({"t": "Locked"}));
}

#[test]
fn a_pass_that_failed_on_a_certificate() {
    let event = Event::PassEnded {
        job_id: "job-1".into(),
        pass: 0,
        outcome: PassOutcome::Failed(PassError::Certificate(certificate(Verdict::Changed, "HP"))),
    };
    let json = round_trip(&event);
    assert_eq!(json["c"]["outcome"]["t"], "Failed");
    assert_eq!(json["c"]["outcome"]["c"]["t"], "Certificate");
    assert_eq!(json["c"]["outcome"]["c"]["c"]["verdict"], "Changed");
    println!("{json}");

    let done = round_trip(&Event::PassEnded {
        job_id: "job-1".into(),
        pass: 0,
        outcome: PassOutcome::Done,
    });
    assert_eq!(done["c"]["outcome"], json!({"t": "Done"}));
    let problem = round_trip(&PassOutcome::Failed(PassError::Problem(Problem {
        title: "Out of paper".into(),
        advice: "Add paper.".into(),
        is_error: true,
    })));
    assert_eq!(problem["c"]["c"]["title"], "Out of paper");
}

#[test]
fn the_startup_reads_from_part_of_its_fields() {
    let startup: Startup =
        serde_json::from_str(r#"{"platform":"Windows","region":"CA","lazy_scan_installed":true}"#)
            .unwrap();
    assert_eq!(startup.region.as_deref(), Some("CA"));
    assert!(startup.lazy_scan_installed);
    assert!(startup.settings_json.is_none());
    let json = round_trip(&startup);
    println!("{json}");
    let empty: Startup = serde_json::from_str("{}").unwrap();
    assert!(empty.platform.is_none());
}

#[test]
fn a_sent_pass_carries_the_job_without_its_plan() {
    let mut rig = Rig::printing(2);
    rig.act(|c| c.print());
    let effect = rig
        .world
        .effects
        .iter()
        .find(|e| matches!(e, Effect::SendPass { .. }))
        .expect("a pass was sent")
        .clone();
    let json = round_trip(&effect);
    assert_eq!(json["t"], "SendPass");
    let c = &json["c"];
    assert_eq!(c["pass"], 0);
    assert!(c["demo_duplex"].is_boolean());
    let job = &c["job"];
    assert!(job.get("plan").is_none());
    assert_eq!(job["kind"], json!({"t": "Documents"}));
    assert_eq!(job["printer"]["id"], "system:Test Printer");
    assert_eq!(job["printer"]["route"], "System");
    assert_eq!(job["settings"]["copies"], 1);
    assert_eq!(job["settings"]["pageSelection"], "all");
    assert_eq!(job["settings"]["reverseOrder"], false);
    assert_eq!(job["settings"]["sides"], "oneSided");
    assert_eq!(job["documents"][0]["path"], "a.pdf");
    assert!(job["range"].is_null());
    println!("{json}");

    let Effect::SendPass { job, .. } = serde_json::from_value::<Effect>(json).unwrap() else {
        panic!("a pass");
    };
    let Effect::SendPass { job: original, .. } = effect else {
        unreachable!();
    };
    assert_eq!(job.settings, original.settings);
    assert_eq!(job.documents, original.documents);
}

#[test]
fn copies_and_order_survive_in_a_job_and_the_snapshot() {
    let mut rig = Rig::printing(3);
    rig.edit(|s| {
        s.copies = 4;
        s.reverse_order = true;
        s.page_selection = lazyprint_layout::PageSelection::Odd;
    });
    let snapshot = serde_json::to_value(rig.core.snapshot()).unwrap();
    assert_eq!(snapshot["settings"]["copies"], 4);
    assert_eq!(snapshot["settings"]["reverseOrder"], true);
    assert_eq!(snapshot["settings"]["pageSelection"], "odd");
    let back: Snapshot = serde_json::from_value(snapshot).unwrap();
    assert_eq!(back.settings.copies, 4);
    assert!(back.settings.reverse_order);
}

#[test]
fn the_snapshot_after_a_print() {
    let mut rig = Rig::printing(2);
    rig.act(|c| c.print());
    let snapshot = rig.core.snapshot();
    assert!(snapshot.job_plan.is_some());
    let json = round_trip(&snapshot);
    assert!(json.get("job_plan").is_none());
    assert_eq!(json["selected_printer"], "system:Test Printer");
    assert_eq!(json["printers"][0]["id"], "system:Test Printer");
    assert_eq!(json["jobs"].as_array().unwrap().len(), 1);
    assert_eq!(json["jobs"][0]["name"], "a.pdf");
    assert_eq!(
        json["documents"][0]["loaded"]["pages"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(json["task"], Value::Null);
    assert!(json["print_label"].is_string());
    println!("{json}");
}

#[test]
fn a_task_is_written_as_its_id() {
    let rig = Rig::new();
    let json = serde_json::to_value(rig.core.snapshot()).unwrap();
    assert_eq!(json["task"], "document");
}
