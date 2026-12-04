//! Cases for the answers that arrive late, twice or out of order, the certificate wait, the restore, and the rules of
//! the decision log that the apps do not follow yet.

mod common;

use common::*;
use lazy_ipp::trust::Verdict;
use lazyprint_jobs::JobState;
use lazyprint_layout::Sides;
use lazyprint_settings::{AppPlatform, PrintTask, QualityChoice};
use lazyprint_state::*;

fn certificate_failure(name: &str) -> PassError {
    PassError::Certificate(certificate(Verdict::Unknown, name))
}

fn a5() -> lazyprint_layout::LayoutSize {
    lazyprint_paper::points_of(Some("a5")).unwrap()
}

fn pages_of(rig: &Rig) -> Vec<lazyprint_layout::LayoutSize> {
    rig.core.documents()[0].loaded.pages.clone()
}

// MARK: A certificate wait

#[test]
fn the_system_stopping_a_job_that_waits_on_a_certificate_cancels_it() {
    let mut rig = Rig::printing(1);
    rig.world.failure = Some(certificate_failure("Test Printer"));
    rig.act(|c| c.print());
    assert!(rig.core.certificate_request().is_some());
    let id = rig.job_id();

    rig.act(|c| c.handle(Event::BackgroundExpired { job_id: id }));

    assert!(rig.core.certificate_request().is_none());
    assert_eq!(rig.core.jobs()[0].state, JobState::Canceled);
    assert_eq!(rig.core.error().unwrap().title, "Printing stopped");
    assert_eq!(rig.core.error().unwrap().detail, BACKGROUND_EXPIRED);
    assert!(!rig.core.is_busy());
    assert_eq!(rig.world.ended.len(), 1);
    assert_eq!(rig.world.passes.len(), 1);
}

#[test]
fn cancelling_a_job_that_waits_on_a_certificate_ends_it_canceled_without_an_error() {
    let mut rig = Rig::printing(1);
    rig.world.failure = Some(certificate_failure("Test Printer"));
    rig.act(|c| c.print());
    assert!(rig.core.certificate_request().is_some());

    rig.act(|c| c.cancel_running_job());

    assert!(rig.core.certificate_request().is_none());
    assert_eq!(rig.core.jobs()[0].state, JobState::Canceled);
    assert!(rig.core.error().is_none());
    assert!(!rig.core.is_busy());
    assert_eq!(rig.world.ended.len(), 1);
}

#[test]
fn a_review_of_another_printers_certificate_does_not_replace_the_one_a_job_waits_on() {
    let mut rig = Rig::quiet();
    rig.with_queue("Test Printer", true, true);
    rig.world.services = vec![network_service("Network Printer", &["192.168.1.30"])];
    let mut check = answer(address("192.168.1.30"), None);
    check.certificate = Some(certificate(Verdict::Changed, "Network Printer"));
    rig.world
        .net_answers
        .insert("Network Printer".into(), check);
    rig.core.start_network();
    rig.refresh();
    rig.act(|c| c.refresh_network_status(false));
    rig.add(&[("a.pdf", FileSpec::Pdf(1))]);
    rig.act(|c| c.select_printer("system:Test Printer"));

    rig.world.failure = Some(certificate_failure("Test Printer"));
    rig.act(|c| c.print());
    assert_eq!(rig.core.certificate_request().unwrap().name, "Test Printer");

    rig.act(|c| c.select_printer(&format!("ipp:{HP_UUID}")));
    assert_eq!(rig.core.certificate_request().unwrap().name, "Test Printer");

    rig.world.failure = None;
    rig.act(|c| c.trust_certificate());
    assert_eq!(rig.core.jobs()[0].state, JobState::Done);
}

// MARK: Text laid out again

fn text_rig() -> Rig {
    let mut rig = Rig::demo();
    rig.edit(|s| s.paper_id = "letter".into());
    rig
}

#[test]
fn a_text_file_opened_while_the_paper_changes_is_laid_out_again_on_the_new_paper() {
    let mut rig = text_rig();
    rig.world.hold_loads = true;
    rig.add(&[("Notes.txt", FileSpec::Text)]);
    assert!(rig.core.is_adding_files());
    rig.edit(|s| s.paper_id = "a5".into());

    rig.world.hold_loads = false;
    for effect in std::mem::take(&mut rig.world.held_loads) {
        let event = rig.world.answer_load(&effect);
        rig.core.handle(event);
    }
    rig.settle();

    assert!(pages_of(&rig).iter().all(|p| *p == a5()));
    assert_eq!(rig.world.relays.len(), 1);
    assert_eq!(rig.world.relays[0].1, a5());
    assert!(!rig.core.is_adding_files());
}

#[test]
fn print_waits_for_a_text_layout_that_is_out() {
    let mut rig = text_rig();
    rig.add(&[("Notes.txt", FileSpec::Text)]);
    assert!(rig.core.can_print());
    rig.world.hold_relays = true;
    rig.edit(|s| s.paper_id = "a5".into());

    assert!(rig.core.is_adding_files());
    assert!(!rig.core.can_print());
    assert_eq!(
        rig.core.print_disabled_reason().as_deref(),
        Some(OPENING_FILES)
    );
    rig.act(|c| c.print());
    assert!(rig.world.passes.is_empty());

    let (document, paper) = rig.world.relays[0];
    let path = rig.core.documents()[0].path.clone();
    rig.act(|c| c.handle(relaid(document, &path, paper, false)));
    assert!(rig.core.can_print());
    assert!(pages_of(&rig).iter().all(|p| *p == a5()));
}

#[test]
fn layouts_that_come_out_of_order_leave_the_document_on_the_last_paper_asked_for() {
    let mut rig = text_rig();
    rig.add(&[("Notes.txt", FileSpec::Text)]);
    rig.world.hold_relays = true;
    rig.edit(|s| s.paper_id = "a5".into());
    rig.edit(|s| s.paper_id = "legal".into());
    let legal = lazyprint_paper::points_of(Some("legal")).unwrap();
    assert_eq!(rig.world.relays.len(), 2);
    let path = rig.core.documents()[0].path.clone();
    let document = rig.world.relays[0].0;

    // The older layout comes first and is dropped; the document is still waiting for the newer one.
    rig.act(|c| c.handle(relaid(document, &path, a5(), false)));
    assert!(rig.core.is_adding_files());
    assert_ne!(pages_of(&rig)[0], a5());

    rig.act(|c| c.handle(relaid(document, &path, legal, false)));
    assert!(!rig.core.is_adding_files());
    assert!(pages_of(&rig).iter().all(|p| *p == legal));

    // A late answer for the older paper changes nothing.
    rig.act(|c| c.handle(relaid(document, &path, a5(), false)));
    assert!(pages_of(&rig).iter().all(|p| *p == legal));
}

#[test]
fn a_layout_that_fails_is_reported_and_not_asked_for_again() {
    let mut rig = text_rig();
    rig.add(&[("Notes.txt", FileSpec::Text)]);
    rig.world.relay_fail = true;
    rig.edit(|s| s.paper_id = "a5".into());

    assert_eq!(rig.world.relays.len(), 1);
    assert!(!rig.core.is_adding_files());
    assert_eq!(rig.core.error().unwrap().title, "Not laid out");
    assert!(rig.core.can_print());
}

#[test]
fn a_text_document_follows_the_paper_of_a_printer_whose_capabilities_arrive_later() {
    let mut rig = Rig::quiet();
    rig.refresh();
    rig.add(&[("a.txt", FileSpec::Text)]);
    assert_ne!(pages_of(&rig)[0], a5());

    rig.world.queues.push(queue("HP LaserJet", true, &[]));
    let mut caps = capabilities(true);
    caps.media.media_ready = vec!["iso_a5_148x210mm".into()];
    rig.world.capable.insert("HP LaserJet".into(), caps);
    rig.refresh();

    let laid = pages_of(&rig)[0];
    assert!((laid.width - a5().width).abs() < 0.1);
    assert!((laid.height - a5().height).abs() < 0.1);
}

#[test]
fn cancelling_the_load_drops_the_files_being_opened() {
    let mut rig = Rig::quiet();
    rig.world.hold_loads = true;
    rig.add(&[("a.pdf", FileSpec::Pdf(1))]);
    assert!(rig.core.is_adding_files());
    rig.act(|c| c.cancel_load());
    assert!(!rig.core.is_adding_files());

    for effect in std::mem::take(&mut rig.world.held_loads) {
        let event = rig.world.answer_load(&effect);
        rig.core.handle(event);
    }
    rig.settle();
    assert!(rig.core.documents().is_empty());
}

// MARK: Backs kept for a restart

#[test]
fn backs_waiting_are_restored_when_the_printer_turns_up_after_the_restore_began() {
    let mut rig = Rig::quiet_with(AppPlatform::Ios, Startup::default());
    rig.with_queue("Test Printer", true, false);
    rig.refresh();
    rig.edit(|s| {
        s.paper_id = "letter".into();
        s.sides = Sides::LongEdge;
    });
    rig.add(&[("a.pdf", FileSpec::Pdf(3))]);
    rig.act(|c| c.print());

    rig.restart(AppPlatform::Ios);
    rig.act(|c| c.restore_backs());
    assert!(rig.core.duplex_card().is_none());

    rig.refresh();
    assert_eq!(rig.core.duplex_card().unwrap().step, DuplexStep::Reload);
    assert_eq!(rig.core.jobs()[0].state, JobState::NeedsUser);
}

#[test]
fn backs_waiting_keep_the_page_turns_so_they_match_the_fronts() {
    let mut rig = Rig::quiet_with(AppPlatform::Ios, Startup::default());
    rig.with_queue("Test Printer", true, false);
    rig.refresh();
    rig.edit(|s| {
        s.paper_id = "letter".into();
        s.sides = Sides::LongEdge;
    });
    rig.add(&[("a.pdf", FileSpec::Pdf(3))]);
    rig.act(|c| c.turn(0, 1));
    rig.act(|c| c.print());

    rig.restart(AppPlatform::Ios);
    rig.refresh();
    rig.act(|c| c.restore_backs());
    rig.act(|c| c.print_backs());

    let fronts = &rig.world.passes[0].0.documents[0].loaded.turns;
    let backs = &rig.world.passes[1].0.documents[0].loaded.turns;
    assert_eq!(fronts, &vec![1, 1, 1]);
    assert_eq!(backs, fronts);
}

// MARK: Answers that are old or twice

#[test]
fn an_answer_for_an_earlier_pass_of_the_job_is_ignored() {
    let mut rig = Rig::manual();
    rig.world.hold_passes = true;
    rig.act(|c| c.print());
    rig.end_pass(PassOutcome::Done);
    rig.act(|c| c.print_backs());
    let id = rig.job_id();
    assert!(rig.core.is_busy());

    // The fronts' pass is reported again.
    rig.act(|c| {
        c.handle(Event::PassEnded {
            job_id: id.clone(),
            pass: 0,
            outcome: PassOutcome::Done,
        })
    });
    assert!(rig.core.is_busy());
    assert_eq!(rig.core.jobs()[0].state, JobState::Sending);

    rig.end_pass(PassOutcome::Done);
    assert!(!rig.core.is_busy());
    assert_eq!(rig.core.jobs()[0].state, JobState::Done);

    // Told twice, the end changes nothing.
    let sent = rig.core.sent_message().map(String::from);
    rig.act(|c| {
        c.handle(Event::PassEnded {
            job_id: id,
            pass: 1,
            outcome: PassOutcome::Failed(PassError::Other("late".into())),
        })
    });
    assert_eq!(rig.core.jobs()[0].state, JobState::Done);
    assert_eq!(rig.core.sent_message().map(String::from), sent);
    assert!(rig.core.error().is_none());
}

#[test]
fn a_network_answer_to_another_request_is_ignored() {
    let mut rig = Rig::quiet();
    rig.world.services = vec![network_service("Network Printer", &["192.168.1.30"])];
    rig.core
        .handle(Event::NetworkServices(rig.world.services.clone()));
    let request = rig
        .core
        .take_effects()
        .into_iter()
        .find_map(|e| match e {
            Effect::ReadNetwork { request, .. } => Some(request),
            _ => None,
        })
        .expect("the printer is read");
    let caps = lazy_ipp::capabilities::Capabilities {
        name: "Network Printer".into(),
        ..Default::default()
    };
    let printer_id = format!("ipp:{HP_UUID}");
    let reply = |request| Event::NetworkRead {
        request,
        printer_id: printer_id.clone(),
        check: answer(address("192.168.1.30"), Some(caps.clone())),
    };

    rig.core.handle(reply(request + 100));
    assert!(rig.core.capabilities().is_none());
    rig.core.handle(reply(request));
    assert_eq!(rig.core.capabilities().unwrap().name, "Network Printer");
    // The same answer again changes nothing and does not panic.
    rig.core.handle(reply(request));
    assert_eq!(rig.core.capabilities().unwrap().name, "Network Printer");
}

#[test]
fn a_capabilities_answer_for_a_printer_that_is_gone_is_ignored() {
    let mut rig = Rig::quiet();
    rig.with_queue("HP LaserJet", true, true);
    rig.refresh();
    rig.core.handle(Event::CapabilitiesRead {
        printer_id: "system:Gone".into(),
        capabilities: Some(capabilities(true)),
    });
    rig.world.queues.push(queue("Gone", false, &[]));
    rig.refresh();
    rig.act(|c| c.select_printer("system:Gone"));
    assert!(rig.core.capabilities().is_none());
}

// MARK: Reads that fail

#[test]
fn a_spooler_that_does_not_answer_keeps_the_queues_last_read() {
    let mut rig = Rig::quiet();
    rig.with_queue("HP LaserJet", true, true);
    rig.refresh();
    rig.world.queues_fail = true;
    rig.refresh();
    let ids: Vec<String> = rig.core.printers().iter().map(|p| p.id.clone()).collect();
    assert_eq!(ids, ["system:HP LaserJet", "demo"]);

    // The failed read is over: the next one is made.
    rig.world.queues_fail = false;
    rig.world.queues.clear();
    rig.refresh();
    assert_eq!(rig.core.printers().len(), 1);
}

#[test]
fn a_network_read_that_fails_ends_and_is_asked_again_on_the_next_refresh() {
    let mut rig = Rig::quiet();
    rig.world.services = vec![network_service("Network Printer", &["192.168.1.30"])];
    rig.world.net_fail = true;
    rig.core.start_network();
    rig.refresh();
    assert_eq!(rig.world.net_requests, 1);
    rig.act(|c| c.refresh_network_status(false));
    assert_eq!(rig.world.net_requests, 2);
}

// MARK: Rules of the decision log

#[test]
fn an_applied_presets_values_win_over_the_printers_and_are_kept_for_it() {
    let mut rig = Rig::quiet();
    rig.with_queue("HP LaserJet", true, true);
    rig.refresh();
    rig.act(|c| c.select_printer("system:HP LaserJet"));
    rig.edit(|s| {
        s.paper_id = "letter".into();
        s.quality = QualityChoice::Best;
    });
    rig.edit(|s| {
        s.paper_id = "a5".into();
        s.quality = QualityChoice::Draft;
    });
    rig.core.save_preset("Notes", false);
    rig.edit(|s| {
        s.paper_id = "legal".into();
        s.quality = QualityChoice::Normal;
    });

    rig.act(|c| c.apply_preset("Notes"));

    assert_eq!(rig.core.settings().paper_id, "a5");
    let kept = rig.core.selected_prefs();
    assert_eq!(kept.paper_id.as_deref(), Some("a5"));
    assert_eq!(kept.quality, Some(QualityChoice::Draft));
}

#[test]
fn switching_printers_while_a_preset_is_in_use_keeps_the_presets_settings() {
    let mut rig = Rig::quiet();
    rig.with_queue("HP LaserJet", true, true);
    rig.with_queue("Brother", false, true);
    rig.refresh();
    rig.act(|c| c.select_printer("system:Brother"));
    rig.edit(|s| s.paper_id = "legal".into());
    rig.act(|c| c.select_printer("system:HP LaserJet"));
    rig.edit(|s| {
        s.paper_id = "a5".into();
        s.quality = QualityChoice::Draft;
    });
    rig.core.save_preset("Notes", false);

    rig.act(|c| c.select_printer("system:Brother"));

    // Brother remembered legal, but the preset in use sets the paper.
    assert_eq!(rig.core.settings().paper_id, "a5");
    assert_eq!(rig.core.settings().quality, QualityChoice::Draft);
    assert_eq!(rig.core.selected_prefs().paper_id.as_deref(), Some("a5"));
}

#[test]
fn a_saved_printer_not_found_yet_is_waited_for_on_every_platform() {
    let mut rig = Rig::quiet();
    rig.with_queue("HP LaserJet", true, true);
    rig.with_queue("Brother", false, true);
    rig.refresh();
    rig.act(|c| c.select_printer("system:Brother"));
    rig.core.flush_settings();
    rig.settle();

    rig.restart(AppPlatform::Mac);
    assert_eq!(
        rig.core.status_message(),
        looking_for("Brother"),
        "the default printer is not used while the saved one is looked for"
    );
    rig.world.queues.pop();
    rig.refresh();
    assert!(rig.core.selected_printer().is_none());
    assert_eq!(
        rig.core.print_disabled_reason(),
        Some(looking_for("Brother"))
    );

    rig.act(|c| c.handle(Event::Timer(Timer::SearchOver)));
    assert_eq!(rig.core.status_message(), printer_not_found("Brother"));

    rig.with_queue("Brother", false, true);
    rig.refresh();
    assert_eq!(rig.core.selected_printer().unwrap().id, "system:Brother");
}

#[test]
fn leaving_the_task_saves_and_clears_the_words_about_the_last_job() {
    let mut rig = Rig::printing(1);
    rig.act(|c| c.print());
    assert!(rig.core.sent_message().is_some());
    let saved = rig.world.saved_settings;

    rig.act(|c| c.clear_task());

    assert!(rig.core.sent_message().is_none());
    assert!(rig.world.saved_settings > saved);
}

#[test]
fn saving_a_preset_saves_the_settings_and_plans_again() {
    let mut rig = Rig::printing(1);
    rig.act(|c| c.start_task(PrintTask::Handouts));
    rig.act(|c| c.print());
    let saved = rig.world.saved_settings;
    rig.core.save_preset("Mine", false);
    rig.settle();

    assert!(rig.core.sent_message().is_none());
    assert!(rig.world.saved_settings > saved);
    let json = rig.world.saved_settings_json.clone().unwrap();
    assert!(!json.contains("handouts"));
}

#[test]
fn the_test_page_and_the_phone_task_are_not_tasks_the_settings_stay_in() {
    let mut rig = Rig::quiet();
    rig.edit(|s| s.task_id = Some(PrintTask::TestPage.raw_value().into()));
    rig.core.flush_settings();
    rig.settle();
    rig.restart(AppPlatform::Mac);
    assert_eq!(rig.core.task(), None);

    rig.edit(|s| s.task_id = Some(PrintTask::FromPhone.raw_value().into()));
    rig.core.flush_settings();
    rig.settle();
    rig.restart(AppPlatform::Mac);
    assert_eq!(rig.core.task(), None);
}

// MARK: Ported from the Swift seam tests

#[test]
fn print_again_plans_again_with_the_printers_capabilities_as_they_are_now() {
    let mut rig = Rig::demo();
    rig.edit(|s| {
        s.paper_id = "letter".into();
        s.sides = Sides::LongEdge;
    });
    rig.add(&[("a.pdf", FileSpec::Pdf(3))]);
    rig.act(|c| c.print());
    let record = rig.core.jobs()[0].id.clone();
    assert_eq!(rig.core.jobs()[0].state, JobState::Done);
    assert!(rig.core.duplex_card().is_none());

    rig.act(|c| c.set_demo_duplex(false));
    rig.act(|c| c.print_again(&record));
    assert_eq!(rig.core.duplex_card().unwrap().step, DuplexStep::Reload);
    assert_eq!(rig.core.jobs()[0].state, JobState::NeedsUser);

    rig.act(|c| c.check_duplex());
    rig.act(|c| c.print_check_back());
    rig.act(|c| c.answer_duplex_check(lazyprint_layout::DuplexCheckAnswer::SameEdge));
    rig.act(|c| c.print_backs());
    assert!(rig.core.duplex_card().is_none());
    let done = rig.core.jobs().iter().find(|j| j.name == "a.pdf").unwrap();
    assert_eq!(done.state, JobState::Done);
}

#[test]
fn the_two_sided_card_holds_no_background_activity_while_it_waits() {
    let mut rig = Rig::manual();
    rig.act(|c| c.print());
    assert_eq!(rig.core.duplex_card().unwrap().step, DuplexStep::Reload);
    assert_eq!(rig.world.begun.len(), 1);
    assert_eq!(rig.world.ended.len(), 1);
}

#[test]
fn a_pass_the_system_gave_no_background_time_is_printed_all_the_same() {
    // The platform may answer BeginBackground with nothing; the pass is sent and ends as any other.
    let mut rig = Rig::printing(1);
    rig.act(|c| c.print());
    assert_eq!(rig.core.jobs()[0].state, JobState::Done);
    assert!(rig.core.error().is_none());
    assert_eq!(rig.world.begun, rig.world.ended);
}

#[test]
fn an_offline_queue_with_an_ip_address_takes_ipps_capabilities_until_its_own_come() {
    let mut rig = Rig::quiet_with(AppPlatform::Ios, Startup::default());
    rig.world.queues = vec![queue("HP LaserJet", true, &[QueueState::Offline])];
    rig.world.services = vec![network_service("HP LaserJet Pro", &["192.168.1.20"])];
    let stand_in = lazy_ipp::capabilities::Capabilities {
        name: "HP LaserJet Pro".into(),
        ..capabilities(false)
    };
    rig.world.net_answers.insert(
        "HP LaserJet Pro".into(),
        answer(address("192.168.1.20"), Some(stand_in)),
    );
    rig.core.start_network();
    rig.refresh();
    rig.act(|c| c.refresh_network_status(false));
    assert_eq!(rig.core.capabilities().unwrap().name, "HP LaserJet Pro");

    rig.world.queues = vec![queue("HP LaserJet", true, &[])];
    rig.world
        .capable
        .insert("HP LaserJet".into(), capabilities(true));
    rig.refresh();

    assert_eq!(rig.core.printers()[0].route, PrinterRoute::System);
    assert_eq!(
        rig.core
            .capabilities()
            .map(|c| c.sides_supported.iter().any(|s| s == "two-sided-long-edge")),
        Some(true)
    );
}

// MARK: Small things

#[test]
fn the_revision_changes_with_every_change_of_state() {
    let mut rig = Rig::quiet();
    let before = rig.core.snapshot().revision;
    rig.core.set_page_range("1-2");
    let after_action = rig.core.snapshot().revision;
    assert_ne!(before, after_action);
    rig.core.handle(Event::Timer(Timer::SearchOver));
    assert_ne!(rig.core.snapshot().revision, after_action);
    rig.settle();
}

#[test]
fn a_pass_carries_the_demo_printers_switches() {
    let mut rig = Rig::demo();
    rig.add(&[("a.pdf", FileSpec::Pdf(1))]);
    rig.act(|c| c.set_demo_duplex(false));
    rig.act(|c| c.print());
    assert_eq!(rig.world.demo_flags.last(), Some(&(false, false)));
}

#[test]
fn the_plan_can_be_had_as_a_job_without_printing_it() {
    let mut rig = Rig::printing(2);
    let job = rig.core.current_sheet_job().expect("a plan is made");
    assert_eq!(job.name, "a.pdf");
    assert_eq!(job.plan.plan.sheets.len(), 2);
    assert_eq!(job.printer.id, "system:Test Printer");
    assert!(rig.core.jobs().is_empty());
    assert!(rig.world.passes.is_empty());
    rig.settle();

    let none = Rig::quiet();
    assert!(none.core.job_plan().is_none());
}

#[test]
fn the_rig_starts_in_the_first_run_document_task() {
    let rig = Rig::new();
    assert!(rig.core.is_first_run());
    assert_eq!(rig.core.task(), Some(PrintTask::Document));
}

#[test]
fn a_saved_job_has_one_copy_and_no_printer_to_wait_for() {
    let mut rig = Rig::quiet();
    rig.edit(|s| {
        s.copies = 3;
        s.paper_id = "letter".into();
    });
    rig.add(&[("a.pdf", FileSpec::Pdf(2))]);
    let job = rig.core.current_sheet_job().expect("a plan is made");
    assert_eq!(job.printer.name, "PDF file");
    assert_eq!(job.settings.copies, 1);
    assert_eq!(job.plan.plan.sheets.len(), 2);
}

#[test]
fn a_bad_page_range_saves_nothing() {
    let mut rig = Rig::printing(3);
    rig.act(|c| c.set_page_range("1-x"));
    assert!(rig.core.current_sheet_job().is_none());
}

#[test]
fn the_jobs_tab_cancels_a_job_that_waits_for_its_backs() {
    let mut rig = Rig::manual();
    rig.act(|c| c.print());
    let id = rig.core.jobs()[0].id.clone();
    rig.act(|c| c.cancel_job(&id));
    assert!(rig.core.duplex_card().is_none());
}

#[test]
fn cancelling_the_load_also_drops_the_batches_waiting_behind_it() {
    let mut rig = Rig::quiet();
    rig.world.hold_loads = true;
    rig.add(&[("a.pdf", FileSpec::Pdf(1))]);
    rig.add(&[("b.pdf", FileSpec::Pdf(1))]);
    rig.act(|c| c.cancel_load());
    assert!(!rig.core.is_adding_files());

    for effect in std::mem::take(&mut rig.world.held_loads) {
        let event = rig.world.answer_load(&effect);
        rig.core.handle(event);
    }
    rig.settle();
    assert!(rig.core.documents().is_empty());
    assert!(rig.world.held_loads.is_empty());
}

#[test]
fn files_added_after_a_cancel_load_normally() {
    let mut rig = Rig::quiet();
    rig.world.hold_loads = true;
    rig.add(&[("a.pdf", FileSpec::Pdf(1))]);
    rig.act(|c| c.cancel_load());
    let late = std::mem::take(&mut rig.world.held_loads);

    rig.world.hold_loads = false;
    rig.add(&[("c.pdf", FileSpec::Pdf(1))]);
    for effect in late {
        let event = rig.world.answer_load(&effect);
        rig.core.handle(event);
    }
    rig.settle();

    let names: Vec<&str> = rig
        .core
        .documents()
        .iter()
        .map(|d| d.path.as_str())
        .collect();
    assert_eq!(names, ["c.pdf"]);
}

#[test]
fn cancelling_while_a_password_is_tried_leaves_the_file_out_without_a_notice() {
    let mut rig = Rig::quiet();
    rig.add(&[("locked.pdf", FileSpec::Locked("secret"))]);
    assert!(rig.core.password_request().is_some());
    rig.world.hold_loads = true;
    rig.act(|c| c.submit_password("secret"));
    assert_eq!(rig.world.held_loads.len(), 1);

    rig.act(|c| c.cancel_load());
    for effect in std::mem::take(&mut rig.world.held_loads) {
        rig.core.handle(Event::FileLoaded {
            request: match effect {
                Effect::LoadFile { request, .. } => request,
                _ => unreachable!(),
            },
            result: Err(LoadError::Unreadable("The operation was canceled.".into())),
        });
    }
    rig.settle();

    assert!(rig.core.error().is_none());
    assert!(rig.core.password_request().is_none());
    assert!(rig.core.documents().is_empty());
}
