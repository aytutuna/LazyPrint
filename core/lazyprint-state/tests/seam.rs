//! The Swift AppStateSeamTests and the behavioural cases of the Windows AppViewModelTests, run against the core.

mod common;

use common::*;
use lazyprint_jobs::JobState;
use lazyprint_layout::Sides;
use lazyprint_settings::{AppPlatform, ColorChoice, PrintTask, QualityChoice};
use lazyprint_state::*;

fn ids(core: &Core) -> Vec<String> {
    core.printers().iter().map(|p| p.id.clone()).collect()
}

// MARK: The printer list

#[test]
fn refresh_lists_the_queues_then_the_demo_printer() {
    let mut rig = Rig::quiet();
    rig.with_queue("HP LaserJet", true, true);
    rig.with_queue("Brother", false, true);
    rig.refresh();
    assert_eq!(
        ids(&rig.core),
        ["system:HP LaserJet", "system:Brother", "demo"]
    );
    assert!(rig.core.has_real_printers());
}

#[test]
fn virtual_queues_are_left_out() {
    let mut rig = Rig::quiet();
    rig.world.queues = vec![
        queue("Microsoft Print to PDF", false, &[]),
        queue("OneNote (Desktop)", false, &[]),
    ];
    rig.refresh();
    assert_eq!(ids(&rig.core), ["demo"]);
    assert!(!rig.core.has_real_printers());
}

#[test]
fn the_demo_printer_is_used_only_when_it_is_chosen() {
    let mut rig = Rig::quiet();
    rig.refresh();
    rig.add(&[("a.pdf", FileSpec::Pdf(3))]);
    assert_eq!(ids(&rig.core), ["demo"]);
    assert!(rig.core.selected_printer().is_none());
    assert_eq!(
        rig.core.print_disabled_reason().as_deref(),
        Some(NO_PRINTER_REASON)
    );
    rig.act(|c| c.select_printer("demo"));
    assert_eq!(rig.core.selected_printer().unwrap().id, "demo");
    assert!(rig.core.capabilities().is_some());
    assert!(rig.core.can_print());
}

#[test]
fn the_default_printer_is_used_until_one_is_chosen() {
    let mut rig = Rig::quiet();
    rig.with_queue("HP LaserJet", false, true);
    rig.with_queue("Brother", true, true);
    rig.refresh();
    assert_eq!(rig.core.selected_printer().unwrap().id, "system:Brother");
    rig.act(|c| c.select_printer("system:HP LaserJet"));
    assert_eq!(
        rig.core.selected_printer().unwrap().id,
        "system:HP LaserJet"
    );
}

#[test]
fn a_printer_that_went_away_is_not_used() {
    let mut rig = Rig::quiet();
    rig.with_queue("HP LaserJet", true, true);
    rig.with_queue("Brother", false, true);
    rig.refresh();
    rig.act(|c| c.select_printer("system:Brother"));
    rig.world.queues.pop();
    rig.refresh();
    assert_eq!(
        rig.core.selected_printer().unwrap().id,
        "system:HP LaserJet"
    );
}

#[test]
fn a_row_says_what_is_wrong_with_its_printer() {
    let mut rig = Rig::quiet();
    rig.world.queues = vec![queue("HP LaserJet", true, &[QueueState::PaperOut])];
    rig.refresh();
    let row = &rig.core.printers()[0];
    assert_eq!(row.problems[0].title, "Out of paper");
    assert_eq!(row.state, PrinterState::Stopped);
}

#[test]
fn the_capabilities_are_read_once_and_kept() {
    let mut rig = Rig::quiet();
    rig.with_queue("HP LaserJet", true, true);
    rig.refresh();
    rig.refresh();
    assert_eq!(rig.world.capability_reads, 1);
    assert_eq!(rig.world.queue_reads, 2);
}

#[test]
fn a_refresh_that_came_while_one_ran_runs_once_more() {
    let mut rig = Rig::quiet();
    rig.with_queue("HP LaserJet", true, true);
    rig.core.refresh_printers();
    rig.core.refresh_printers();
    rig.settle();
    assert_eq!(rig.world.queue_reads, 2);
}

#[test]
fn each_printer_brings_back_its_own_paper_sides_color_and_quality() {
    let mut rig = Rig::quiet();
    rig.with_queue("HP LaserJet", true, true);
    rig.with_queue("Brother", false, true);
    rig.refresh();
    rig.edit(|s| {
        s.paper_id = "a5".into();
        s.color = ColorChoice::Gray;
        s.quality = QualityChoice::Best;
        s.sides = Sides::LongEdge;
        s.copies = 3;
    });

    // A printer never used keeps what is in front of the user, and then remembers it too.
    rig.act(|c| c.select_printer("system:Brother"));
    assert_eq!(rig.core.settings().paper_id, "a5");
    assert_eq!(rig.core.settings().sides, Sides::LongEdge);
    rig.edit(|s| {
        s.paper_id = "legal".into();
        s.color = ColorChoice::Color;
        s.sides = Sides::OneSided;
    });

    rig.act(|c| c.select_printer("system:HP LaserJet"));
    assert_eq!(rig.core.settings().paper_id, "a5");
    assert_eq!(rig.core.settings().color, ColorChoice::Gray);
    assert_eq!(rig.core.settings().sides, Sides::LongEdge);
    assert_eq!(rig.core.settings().copies, 3);

    rig.act(|c| c.select_printer("system:Brother"));
    assert_eq!(rig.core.settings().paper_id, "legal");
    assert_eq!(rig.core.settings().color, ColorChoice::Color);
    assert_eq!(rig.core.settings().quality, QualityChoice::Best);
    assert_eq!(rig.core.settings().sides, Sides::OneSided);

    // They are kept across a restart.
    rig.core.flush_settings();
    rig.settle();
    rig.restart(AppPlatform::Mac);
    rig.refresh();
    rig.act(|c| c.select_printer("system:HP LaserJet"));
    assert_eq!(rig.core.settings().paper_id, "a5");
    assert_eq!(rig.core.settings().sides, Sides::LongEdge);
    assert_eq!(rig.core.settings().color, ColorChoice::Gray);
}

#[test]
fn a_booklet_task_sets_the_booklet_and_keeps_the_rest() {
    let mut rig = Rig::demo();
    rig.act(|c| c.start_task(PrintTask::Booklet));
    assert!(rig.core.settings().booklet);
    assert_eq!(rig.core.task(), Some(PrintTask::Booklet));
}

#[test]
fn leaving_the_task_keeps_the_settings() {
    let mut rig = Rig::demo();
    rig.act(|c| c.start_task(PrintTask::Booklet));
    rig.act(|c| c.clear_task());
    assert!(rig.core.settings().booklet);
    assert_eq!(rig.core.task(), None);
}

#[test]
fn saving_a_preset_keeps_the_options_under_the_trimmed_name_and_checks_it() {
    let mut rig = Rig::demo();
    rig.edit(|s| s.paper_id = "a5".into());
    let check = rig.core.save_preset("  Small  ", false);
    rig.settle();
    assert_eq!(check, lazyprint_settings::PresetNameCheck::Ok);
    assert_eq!(rig.core.user_presets()[0].name, "Small");
    assert_eq!(rig.core.applied_preset(), Some("Small"));
}

#[test]
fn a_bad_preset_name_saves_nothing() {
    let mut rig = Rig::demo();
    let check = rig.core.save_preset("   ", false);
    assert_ne!(check, lazyprint_settings::PresetNameCheck::Ok);
    assert!(rig.core.user_presets().is_empty());
}

#[test]
fn a_preset_name_in_use_asks_before_it_replaces() {
    let mut rig = Rig::demo();
    rig.core.save_preset("Small", false);
    let again = rig.core.save_preset("small", false);
    assert_eq!(again, lazyprint_settings::PresetNameCheck::Exists);
    assert_eq!(rig.core.user_presets().len(), 1);
    assert_eq!(
        rig.core.save_preset("small", true),
        lazyprint_settings::PresetNameCheck::Ok
    );
    assert_eq!(rig.core.user_presets().len(), 1);
}

#[test]
fn applying_a_preset_sets_the_options_and_leaves_copies_and_the_task() {
    let mut rig = Rig::demo();
    rig.edit(|s| {
        s.paper_id = "a5".into();
        s.sides = Sides::LongEdge;
    });
    rig.core.save_preset("Notes", false);
    rig.act(|c| c.start_task(PrintTask::Photos));
    rig.edit(|s| s.copies = 3);

    rig.act(|c| c.apply_preset("notes"));

    let s = rig.core.settings();
    assert_eq!(s.paper_id, "a5");
    assert_eq!(s.sides, Sides::LongEdge);
    assert_eq!(s.photo_size_id, "page");
    assert_eq!(s.copies, 3);
    assert_eq!(s.task_id, None);
    assert_eq!(rig.core.task(), None);
    let preset = rig.core.user_presets()[0].clone();
    assert!(rig.core.is_current(&preset));
}

#[test]
fn the_preset_check_goes_when_an_option_differs() {
    let mut rig = Rig::demo();
    rig.core.save_preset("Small", false);
    let preset = rig.core.user_presets()[0].clone();
    assert!(rig.core.is_current(&preset));
    rig.edit(|s| s.quality = QualityChoice::Best);
    assert!(!rig.core.is_current(&preset));
    rig.edit(|s| s.quality = QualityChoice::Normal);
    assert!(rig.core.is_current(&preset));
}

#[test]
fn deleting_a_preset_removes_it_and_its_check() {
    let mut rig = Rig::demo();
    rig.core.save_preset("Small", false);
    rig.act(|c| c.delete_preset("Small"));
    assert!(rig.core.user_presets().is_empty());
    assert_eq!(rig.core.applied_preset(), None);
}

#[test]
fn renaming_a_preset_keeps_the_options_and_the_check() {
    let mut rig = Rig::demo();
    rig.edit(|s| s.paper_id = "a5".into());
    rig.core.save_preset("Small", false);
    rig.core.rename_preset("Small", "Tiny");
    rig.settle();
    assert_eq!(rig.core.user_presets()[0].name, "Tiny");
    assert_eq!(rig.core.applied_preset(), Some("Tiny"));
}

#[test]
fn settings_survive_a_restart_from_the_same_files() {
    let mut rig = Rig::demo();
    rig.act(|c| c.start_task(PrintTask::Handouts));
    rig.edit(|s| {
        s.copies = 4;
        s.collate = false;
    });
    // The save waits for the edits to pause: the app ending writes it at once.
    rig.core.flush_settings();
    let json = rig
        .core
        .take_effects()
        .into_iter()
        .rev()
        .find_map(|e| match e {
            Effect::SaveSettings { json, .. } => Some(json),
            _ => None,
        })
        .expect("settings were saved");
    let next = Core::new(Startup {
        settings_json: Some(json),
        platform: Some(AppPlatform::Mac),
        ..Startup::default()
    });
    assert!(!next.is_first_run());
    assert_eq!(next.settings().copies, 1);
    assert!(!next.settings().collate);
    assert_eq!(next.settings().pages_per_sheet, 2);
    assert_eq!(next.task(), Some(PrintTask::Handouts));
}

#[test]
fn a_copy_count_is_kept_in_range() {
    let mut rig = Rig::quiet();
    rig.edit(|s| s.copies = 0);
    assert_eq!(rig.core.settings().copies, 1);
    rig.edit(|s| s.copies = 5000);
    assert!(rig.core.settings().copies <= 99);
}

#[test]
fn a_first_run_starts_in_the_document_task() {
    let core = Core::new(Startup {
        platform: Some(AppPlatform::Mac),
        ..Startup::default()
    });
    assert!(core.is_first_run());
    assert_eq!(core.task(), Some(PrintTask::Document));
}

#[test]
fn the_test_page_waits_for_a_printer() {
    let rig = Rig::quiet();
    assert!(rig.core.test_page_block().is_some());
}

#[test]
fn scan_and_print_opens_lazy_scan_when_it_is_installed() {
    let mut rig = Rig::quiet_with(
        AppPlatform::Mac,
        Startup {
            lazy_scan_installed: true,
            ..Startup::default()
        },
    );
    assert!(rig.core.task_availability(PrintTask::ScanAndPrint).is_ok());
    rig.act(|c| c.start_task(PrintTask::ScanAndPrint));
    assert!(rig.world.opened_scan);

    let mut without = Rig::quiet();
    assert!(
        without
            .core
            .task_availability(PrintTask::ScanAndPrint)
            .is_err()
    );
    without.act(|c| c.start_task(PrintTask::ScanAndPrint));
    assert!(!without.world.opened_scan);
    assert_eq!(without.core.task(), None);
}

// MARK: Files and passwords

#[test]
fn print_needs_a_document() {
    let rig = Rig::demo();
    assert!(!rig.core.can_print());
    assert_eq!(
        rig.core.print_disabled_reason().as_deref(),
        Some("Add files to print")
    );
    assert_eq!(rig.core.print_label(), "Print");
}

#[test]
fn the_print_label_says_how_many_sheets_it_will_use() {
    let mut rig = Rig::demo();
    rig.add(&[("a.pdf", FileSpec::Pdf(3))]);
    rig.edit(|s| s.paper_id = "letter".into());
    assert!(rig.core.can_print());
    assert_eq!(rig.core.print_label(), "Print 3 sheets");
    rig.act(|c| c.set_page_range("1-2"));
    assert_eq!(rig.core.print_label(), "Print 2 sheets");
}

#[test]
fn copies_show_on_the_print_label_and_the_sent_message() {
    let mut rig = Rig::demo();
    rig.add(&[("a.pdf", FileSpec::Pdf(2))]);
    rig.edit(|s| {
        s.paper_id = "letter".into();
        s.copies = 3;
    });
    assert_eq!(rig.core.print_label(), "Print 2 sheets \u{00D7} 3");
    rig.act(|c| c.print());
    assert_eq!(
        rig.core.sent_message(),
        Some("Sent 2 sheets \u{00D7} 3 to Demo Printer")
    );
}

#[test]
fn a_page_range_past_the_end_is_reported_and_stops_print() {
    let mut rig = Rig::printing(1);
    rig.act(|c| c.set_page_range("9"));
    assert!(rig.core.page_range_error().is_some());
    assert!(!rig.core.can_print());
}

#[test]
fn a_file_that_cannot_be_read_is_reported_and_the_others_go_in() {
    let mut rig = Rig::quiet();
    rig.add(&[("report.docx", FileSpec::Bad), ("b.pdf", FileSpec::Pdf(1))]);
    let names: Vec<_> = rig
        .core
        .documents()
        .iter()
        .map(|d| d.loaded.name.clone())
        .collect();
    assert_eq!(names, ["b.pdf"]);
    assert_eq!(rig.core.error().unwrap().title, "Not added");
}

#[test]
fn a_locked_pdf_asks_for_its_password_and_is_not_reported_unreadable() {
    let mut rig = Rig::quiet();
    rig.add(&[
        ("locked.pdf", FileSpec::Locked("secret")),
        ("b.pdf", FileSpec::Pdf(1)),
    ]);
    assert_eq!(rig.core.documents().len(), 1);
    assert_eq!(
        rig.core.password_request(),
        Some(&PasswordRequest {
            name: "locked.pdf".into(),
            wrong: false
        })
    );
    assert!(rig.core.error().is_none());
}

#[test]
fn the_right_password_adds_the_document_and_asks_nothing_more() {
    let mut rig = Rig::quiet();
    rig.add(&[("locked.pdf", FileSpec::Locked("secret"))]);
    rig.act(|c| c.submit_password("secret"));
    assert_eq!(rig.core.documents().len(), 1);
    assert_eq!(rig.core.documents()[0].path, "locked.pdf");
    assert!(rig.core.password_request().is_none());
    assert_eq!(rig.core.page_count(), 1);
}

#[test]
fn a_wrong_password_asks_again() {
    let mut rig = Rig::quiet();
    rig.add(&[("locked.pdf", FileSpec::Locked("secret"))]);
    rig.act(|c| c.submit_password("guess"));
    assert!(rig.core.documents().is_empty());
    assert_eq!(
        rig.core.password_request(),
        Some(&PasswordRequest {
            name: "locked.pdf".into(),
            wrong: true
        })
    );
}

#[test]
fn skipping_a_password_leaves_the_file_out_and_asks_about_the_next() {
    let mut rig = Rig::quiet();
    rig.add(&[
        ("one.pdf", FileSpec::Locked("one")),
        ("two.pdf", FileSpec::Locked("two")),
    ]);
    rig.act(|c| c.skip_password());
    assert!(rig.core.documents().is_empty());
    assert_eq!(
        rig.core.error().unwrap().detail,
        password_left_out("one.pdf")
    );
    // The next question waits for the alert to go away.
    assert!(rig.core.password_request().is_none());
    rig.act(|c| c.handle(Event::Timer(Timer::NextPassword)));
    assert_eq!(rig.core.password_request().unwrap().name, "two.pdf");
}

#[test]
fn files_added_while_a_job_runs_wait_and_are_added_when_it_ends() {
    let mut rig = Rig::printing(1);
    rig.world.hold_passes = true;
    rig.act(|c| c.print());
    assert!(rig.core.is_busy());
    rig.add(&[("b.pdf", FileSpec::Pdf(1))]);
    assert_eq!(rig.core.documents().len(), 1);
    assert_eq!(rig.core.error().unwrap().title, FILES_QUEUED_TITLE);
    rig.end_pass(PassOutcome::Done);
    assert_eq!(rig.core.documents().len(), 2);
    assert!(rig.core.error().is_none());
}

#[test]
fn queued_files_are_added_in_the_order_they_came() {
    let mut rig = Rig::printing(1);
    rig.world.hold_passes = true;
    rig.act(|c| c.print());
    rig.add(&[("b.pdf", FileSpec::Pdf(1))]);
    rig.add(&[("c.pdf", FileSpec::Pdf(1))]);
    rig.end_pass(PassOutcome::Done);
    let names: Vec<_> = rig
        .core
        .documents()
        .iter()
        .map(|d| d.loaded.name.clone())
        .collect();
    assert_eq!(names, ["a.pdf", "b.pdf", "c.pdf"]);
}

#[test]
fn files_the_caller_could_not_try_are_reported_with_the_ones_that_fail() {
    let mut rig = Rig::quiet();
    rig.world.files.insert("report.docx".into(), FileSpec::Bad);
    rig.world.files.insert("b.pdf".into(), FileSpec::Pdf(1));
    rig.act(|c| {
        c.add_files(
            vec!["report.docx".into(), "b.pdf".into()],
            vec![("gone.pdf".into(), "Not from here.".into())],
        )
    });
    assert_eq!(rig.core.documents().len(), 1);
    let detail = rig.core.error().unwrap().detail.clone();
    let lines: Vec<&str> = detail.split('\n').collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0], "gone.pdf: Not from here.");
    assert!(lines[1].starts_with("report.docx: "));
}

#[test]
fn documents_can_be_moved_and_removed() {
    let mut rig = Rig::quiet();
    rig.add(&[
        ("a.pdf", FileSpec::Pdf(1)),
        ("b.pdf", FileSpec::Pdf(2)),
        ("c.pdf", FileSpec::Pdf(3)),
    ]);
    let names = |r: &Rig| -> Vec<String> {
        r.core
            .documents()
            .iter()
            .map(|d| d.loaded.name.clone())
            .collect()
    };
    rig.act(|c| c.move_document(0, 1));
    assert_eq!(names(&rig), ["b.pdf", "a.pdf", "c.pdf"]);
    rig.act(|c| c.remove(1));
    assert_eq!(names(&rig), ["b.pdf", "c.pdf"]);
}

#[test]
fn adding_files_is_set_until_the_last_work_is_done() {
    let mut rig = Rig::demo();
    assert!(!rig.core.is_adding_files());
    rig.core.begin_adding_files();
    assert!(rig.core.is_adding_files());
    assert_eq!(
        rig.core.print_disabled_reason().as_deref(),
        Some("Opening files\u{2026}")
    );
    assert_eq!(rig.core.status_message(), "Opening files\u{2026}");
    rig.core.begin_adding_files();
    rig.core.end_adding_files();
    assert!(rig.core.is_adding_files());
    rig.core.end_adding_files();
    assert!(!rig.core.is_adding_files());
}

#[test]
fn the_page_range_goes_with_the_last_document_only() {
    let mut rig = Rig::quiet();
    rig.add(&[("a.pdf", FileSpec::Pdf(2)), ("b.pdf", FileSpec::Pdf(2))]);
    rig.act(|c| c.set_page_range("1-3"));
    rig.act(|c| c.remove(0));
    assert_eq!(rig.core.page_range(), "1-3");
    rig.act(|c| c.remove(0));
    assert_eq!(rig.core.page_range(), "");
    rig.add(&[("c.pdf", FileSpec::Pdf(1))]);
    assert_eq!(rig.core.page_count(), 1);
    assert!(rig.core.page_range_error().is_none());
}

#[test]
fn turning_a_file_stays_with_it_when_moved() {
    let mut rig = Rig::quiet();
    rig.add(&[("a.pdf", FileSpec::Pdf(2)), ("b.pdf", FileSpec::Pdf(1))]);
    rig.act(|c| c.turn(0, 1));
    rig.act(|c| c.move_document(0, 1));
    assert_eq!(rig.core.documents()[1].loaded.turns, [1, 1]);
    assert!(!rig.core.documents()[0].loaded.is_turned());
}

#[test]
fn turning_the_shown_side_turns_its_pages_and_stays_on_them() {
    let mut rig = Rig::quiet();
    rig.add(&[("a.pdf", FileSpec::Pdf(3))]);
    rig.core.set_preview_side(1);
    assert!(rig.core.can_turn_pages(&[1]));
    rig.act(|c| c.turn_pages(&[1], -1));
    assert_eq!(rig.core.documents()[0].loaded.turns, [0, 3, 0]);
    assert_eq!(rig.core.preview_side(), 1);
}

#[test]
fn a_printed_job_is_recorded_and_says_what_was_sent() {
    let mut rig = Rig::printing(1);
    rig.act(|c| c.print());
    assert_eq!(rig.world.passes.len(), 1);
    let job = rig.last_job();
    assert_eq!(job.name, "a.pdf");
    assert_eq!(job.printer.id, "system:Test Printer");
    assert_eq!(
        rig.core.sent_message(),
        Some("Sent 1 sheet to Test Printer")
    );
    let states: Vec<_> = rig.core.jobs().iter().map(|j| j.state).collect();
    assert_eq!(states, [JobState::Done]);
    assert!(!rig.core.is_busy());
}

#[test]
fn a_failed_job_puts_its_problem_in_the_error_bar() {
    let mut rig = Rig::printing(1);
    let problem = lazy_ipp::problems::Problem {
        title: "Paper jam".into(),
        advice: "Clear the jammed paper, then press Resume.".into(),
        is_error: true,
    };
    rig.world.failure = Some(PassError::Problem(problem));
    rig.act(|c| c.print());
    let error = rig.core.error().unwrap();
    assert_eq!(error.title, "Paper jam");
    assert_eq!(error.detail, "Clear the jammed paper, then press Resume.");
    assert_eq!(error.problem.as_ref().unwrap().title, "Paper jam");
    assert!(error.suggests_troubleshooter);
    assert_eq!(rig.core.jobs()[0].state, JobState::Failed);
    assert!(!rig.core.is_busy());
}

#[test]
fn a_failed_job_that_names_no_problem_is_titled_by_what_could_not_be_done() {
    let mut rig = Rig::printing(1);
    rig.world.failure = Some(PassError::Print(PrintError::Unreachable {
        name: "Test Printer".into(),
        reason: "no answer".into(),
    }));
    rig.act(|c| c.print());
    let error = rig.core.error().unwrap();
    assert_eq!(error.title, "Couldn't print");
    assert!(error.detail.contains("Test Printer"));
    assert!(error.suggests_troubleshooter);
    assert!(rig.core.sent_message().is_none());
    assert_eq!(rig.core.jobs()[0].state, JobState::Failed);
}

#[test]
fn a_lost_contact_after_the_job_was_sent_says_so() {
    let mut rig = Rig::printing(1);
    rig.world.failure = Some(PassError::Print(PrintError::LostContact {
        name: "Test Printer".into(),
    }));
    rig.act(|c| c.print());
    let error = rig.core.error().unwrap();
    assert_eq!(error.title, "Lost contact with Test Printer");
    assert_eq!(
        error.detail,
        "The job was sent before the printer stopped answering. Check the printer before printing it again."
    );
    assert!(error.suggests_troubleshooter);
}

#[test]
fn a_job_that_is_not_about_reaching_the_printer_does_not_offer_the_troubleshooter() {
    let mut rig = Rig::printing(1);
    rig.world.failure = Some(PassError::Other("The disk is full.".into()));
    rig.act(|c| c.print());
    assert!(!rig.core.error().unwrap().suggests_troubleshooter);
}

#[test]
fn dismissing_the_error_and_the_sent_bar_clears_them() {
    let mut rig = Rig::printing(1);
    rig.add(&[("missing.pdf", FileSpec::Bad)]);
    assert!(rig.core.error().is_some());
    rig.core.dismiss_error();
    assert!(rig.core.error().is_none());
    rig.act(|c| c.print());
    assert!(rig.core.sent_message().is_some());
    rig.core.dismiss_sent();
    assert!(rig.core.sent_message().is_none());
}

#[test]
fn cancelling_a_running_job_marks_it_canceled_without_an_error() {
    let mut rig = Rig::printing(1);
    rig.world.hold_passes = true;
    rig.act(|c| c.print());
    assert!(rig.core.is_busy());
    let id = rig.core.jobs()[0].id.clone();
    rig.act(|c| c.cancel_job(&id));
    assert_eq!(rig.world.cancels, [id]);
    rig.end_pass(PassOutcome::Canceled);
    let states: Vec<_> = rig.core.jobs().iter().map(|j| j.state).collect();
    assert_eq!(states, [JobState::Canceled]);
    assert!(rig.core.error().is_none());
    assert!(!rig.core.is_busy());
}

#[test]
fn cancelling_says_canceling_and_ignores_later_reports_until_the_pass_ends() {
    let mut rig = Rig::printing(1);
    rig.world.hold_passes = true;
    rig.act(|c| c.print());
    let id = rig.core.jobs()[0].id.clone();
    rig.act(|c| c.cancel_job(&id));
    assert_eq!(rig.core.status_message(), CANCELING);
    assert_eq!(rig.core.jobs()[0].detail.as_deref(), Some(CANCELING));

    rig.report(JobState::Printing, 1);
    assert_eq!(rig.core.status_message(), CANCELING);
    assert_eq!(rig.core.jobs()[0].detail.as_deref(), Some(CANCELING));

    rig.end_pass(PassOutcome::Canceled);
    assert_eq!(rig.core.jobs()[0].state, JobState::Canceled);
    assert!(rig.core.jobs()[0].detail.is_none());
    assert_ne!(rig.core.status_message(), CANCELING);
}

#[test]
fn a_pass_that_was_asked_to_stop_ends_canceled_whatever_it_reports() {
    let mut rig = Rig::printing(1);
    rig.world.hold_passes = true;
    rig.act(|c| c.print());
    rig.act(|c| c.cancel_running_job());
    rig.end_pass(PassOutcome::Failed(PassError::Other("It stopped.".into())));
    assert_eq!(rig.core.jobs()[0].state, JobState::Canceled);
    assert!(rig.core.error().is_none());
}

#[test]
fn a_late_report_of_fewer_sides_does_not_move_the_count_back() {
    let mut rig = Rig::printing(6);
    rig.world.hold_passes = true;
    rig.act(|c| c.print());
    rig.report(JobState::Printing, 2);
    rig.report(JobState::Printing, 1);
    assert!(rig.core.status_message().starts_with("Printing 3 of"));
}

#[test]
fn a_waiting_job_with_a_detail_shows_the_detail_instead_of_the_count() {
    let mut rig = Rig::printing(1);
    rig.world.hold_passes = true;
    rig.act(|c| c.print());
    let id = rig.job_id();
    rig.core.handle(Event::PassProgress {
        job_id: id,
        pass: 0,
        status: JobStatus {
            state: JobState::Waiting,
            sides_done: 0,
            detail: Some("Out of paper".into()),
            cancelable: true,
        },
    });
    assert_eq!(
        rig.core.status_message(),
        "Waiting for Test Printer: Out of paper"
    );
}

#[test]
fn can_cancel_job_is_false_once_the_printer_has_the_job_and_true_again_afterwards() {
    let mut rig = Rig::printing(1);
    rig.world.hold_passes = true;
    rig.act(|c| c.print());
    let id = rig.job_id();
    rig.core.handle(Event::PassProgress {
        job_id: id,
        pass: 0,
        status: JobStatus {
            state: JobState::Sending,
            sides_done: 1,
            detail: None,
            cancelable: false,
        },
    });
    assert!(!rig.core.can_cancel_job());
    rig.end_pass(PassOutcome::Done);
    assert!(rig.core.can_cancel_job());
}

#[test]
fn a_page_range_that_does_not_parse_keeps_the_plan_of_the_last_one_that_did() {
    let mut rig = Rig::printing(3);
    rig.act(|c| c.set_page_range("1-2"));
    let before = rig.core.job_plan().cloned();
    rig.act(|c| c.set_page_range("1-x"));
    assert!(before.is_some());
    assert_eq!(rig.core.job_plan().cloned(), before);
    assert!(rig.core.page_range_error().is_some());
    rig.act(|c| c.set_page_range(""));
    assert_ne!(rig.core.job_plan().cloned(), before);
}

#[test]
fn a_pass_runs_inside_one_background_activity() {
    let mut rig = Rig::printing(1);
    rig.act(|c| c.print());
    assert_eq!(rig.world.begun.len(), 1);
    assert_eq!(rig.world.ended, rig.world.begun);
    assert!(rig.core.error().is_none());
}

#[test]
fn a_pass_that_the_system_stops_is_canceled_and_the_bar_says_to_print_again() {
    let mut rig = Rig::printing(1);
    rig.world.hold_passes = true;
    rig.act(|c| c.print());
    let id = rig.job_id();
    rig.act(|c| c.handle(Event::BackgroundExpired { job_id: id.clone() }));
    assert_eq!(rig.world.cancels, [id]);
    rig.end_pass(PassOutcome::Canceled);
    assert_eq!(rig.core.jobs()[0].state, JobState::Canceled);
    let error = rig.core.error().unwrap();
    assert_eq!(error.title, "Printing stopped");
    assert_eq!(error.detail, BACKGROUND_EXPIRED);
    assert!(rig.core.sent_message().is_none());
    assert!(!rig.core.is_busy());
    assert_eq!(rig.world.ended.len(), 1);
}

#[test]
fn after_the_system_stops_a_pass_it_is_printed_again_without_the_old_words() {
    let mut rig = Rig::printing(1);
    rig.world.hold_passes = true;
    rig.act(|c| c.print());
    let id = rig.job_id();
    rig.act(|c| c.handle(Event::BackgroundExpired { job_id: id }));
    rig.end_pass(PassOutcome::Canceled);

    rig.world.hold_passes = false;
    let first = rig.core.jobs()[0].id.clone();
    rig.act(|c| c.print_again(&first));
    assert!(rig.core.error().is_none());
    let states: Vec<_> = rig.core.jobs().iter().map(|j| j.state).collect();
    assert_eq!(states, [JobState::Done, JobState::Canceled]);
    assert_eq!(rig.world.begun.len(), 2);
}

#[test]
fn jobs_are_listed_newest_first_and_print_again_makes_another_of_the_same() {
    let mut rig = Rig::printing(2);
    rig.act(|c| c.print());
    let first = rig.core.jobs()[0].id.clone();
    rig.act(|c| c.print_again(&first));
    assert_eq!(rig.core.jobs().len(), 2);
    assert_ne!(rig.core.jobs()[0].id, first);
    assert_eq!(rig.world.passes.len(), 2);
    assert_eq!(rig.world.passes[0].0.name, rig.world.passes[1].0.name);
}

#[test]
fn print_again_says_too_old_when_the_inputs_are_gone() {
    let mut rig = Rig::printing(1);
    for _ in 0..12 {
        rig.act(|c| c.print());
    }
    let oldest = rig.core.jobs().last().unwrap().id.clone();
    rig.act(|c| c.print_again(&oldest));
    let error = rig.core.error().unwrap();
    assert!(error.is_notice);
    assert_eq!(error.detail, TOO_OLD);
}

#[test]
fn editing_the_settings_clears_the_words_about_the_last_job() {
    let mut rig = Rig::printing(1);
    rig.act(|c| c.print());
    assert!(rig.core.sent_message().is_some());
    rig.edit(|s| s.copies = 2);
    assert!(rig.core.sent_message().is_none());
}

#[test]
fn the_test_page_prints_at_once_on_the_printer_in_use() {
    let mut rig = Rig::printing(1);
    assert!(rig.core.test_page_block().is_none());
    rig.act(|c| c.print_test_page());
    assert_eq!(rig.last_job().kind, JobKind::TestPage);
    assert_eq!(rig.core.jobs()[0].state, JobState::Done);
}

// MARK: Printing by hand on both sides

fn names(rig: &Rig) -> Vec<String> {
    rig.core
        .documents()
        .iter()
        .map(|d| d.loaded.name.clone())
        .collect()
}

#[test]
fn the_fronts_go_first_then_the_card_waits_for_the_backs() {
    let mut rig = Rig::manual();
    assert_eq!(rig.core.print_label(), "Print the fronts");
    rig.act(|c| c.print());
    assert_eq!(rig.world.passes.len(), 1);
    assert_eq!(rig.world.passes[0].1, 0);
    let card = rig.core.duplex_card().unwrap();
    assert_eq!(card.step, DuplexStep::Reload);
    assert_eq!(rig.core.jobs()[0].state, JobState::NeedsUser);
    assert_eq!(rig.world.begun.len(), 1);
    assert_eq!(rig.world.ended.len(), 1);
    assert!(rig.core.sent_message().is_none());
    assert_eq!(names(&rig), ["a.pdf"]);
}

#[test]
fn printing_the_backs_sends_the_second_pass_of_the_same_job_and_finishes_it() {
    let mut rig = Rig::manual();
    rig.act(|c| c.print());
    rig.act(|c| c.print_backs());
    assert_eq!(rig.world.passes.len(), 2);
    assert_eq!(rig.world.passes[1].1, 1);
    assert_eq!(rig.world.passes[0].0.id, rig.world.passes[1].0.id);
    assert!(rig.core.duplex_card().is_none());
    assert_eq!(rig.core.jobs()[0].state, JobState::Done);
    assert!(rig.core.sent_message().is_some());
    assert_eq!(rig.core.jobs().len(), 1);
}

#[test]
fn print_is_not_offered_while_the_card_is_up() {
    let mut rig = Rig::manual();
    rig.act(|c| c.print());
    assert!(!rig.core.can_print());
    assert_eq!(
        rig.core.print_disabled_reason().as_deref(),
        Some(FINISH_TWO_SIDED)
    );
}

#[test]
fn a_fronts_pass_that_fails_shows_no_card() {
    let mut rig = Rig::manual();
    rig.world.failure = Some(PassError::Other("It failed.".into()));
    rig.act(|c| c.print());
    assert!(rig.core.duplex_card().is_none());
    assert_eq!(rig.core.jobs()[0].state, JobState::Failed);
}

#[test]
fn a_back_that_fails_leaves_the_card_up_to_try_again() {
    let mut rig = Rig::manual();
    rig.act(|c| c.print());
    rig.world.failure = Some(PassError::Other("It failed.".into()));
    rig.act(|c| c.print_backs());
    assert_eq!(rig.core.duplex_card().unwrap().step, DuplexStep::Reload);
    assert!(rig.core.error().is_some());
    rig.world.failure = None;
    rig.act(|c| c.print_backs());
    assert!(rig.core.duplex_card().is_none());
    assert_eq!(rig.core.jobs()[0].state, JobState::Done);
}

#[test]
fn cancelling_the_card_leaves_the_fronts_printed_and_frees_print() {
    let mut rig = Rig::manual();
    rig.act(|c| c.print());
    rig.act(|c| c.cancel_manual_duplex());
    assert!(rig.core.duplex_card().is_none());
    assert_eq!(rig.core.jobs()[0].state, JobState::Canceled);
    assert!(rig.core.can_print());
}

#[test]
fn the_check_prints_both_sides_of_one_sheet_and_asks_how_the_arrows_point() {
    let mut rig = Rig::manual();
    rig.act(|c| c.print());
    rig.act(|c| c.check_duplex());
    assert_eq!(rig.last_job().kind, JobKind::CheckFront);
    assert_eq!(rig.core.duplex_card().unwrap().step, DuplexStep::CheckBack);
    rig.act(|c| c.print_check_back());
    assert!(matches!(rig.last_job().kind, JobKind::CheckBack { .. }));
    assert_eq!(
        rig.core.duplex_card().unwrap().step,
        DuplexStep::CheckAnswer
    );
    assert_eq!(rig.core.duplex_card().unwrap().text, CHECK_QUESTION);
    assert_eq!(rig.core.status(), CHECK_TITLE);
}

#[test]
fn the_reload_card_counts_the_copies_the_printer_makes() {
    let mut rig = Rig::manual();
    rig.edit(|s| s.copies = 3);
    rig.act(|c| c.print());
    assert_eq!(rig.core.duplex_card().unwrap().sheets, 6);
}

#[test]
fn printing_the_backs_on_a_phone_keeps_them_for_a_restart() {
    let mut rig = Rig::quiet_with(AppPlatform::Ios, Startup::default());
    rig.with_queue("Test Printer", true, false);
    rig.refresh();
    rig.edit(|s| {
        s.paper_id = "letter".into();
        s.sides = Sides::LongEdge;
    });
    rig.add(&[("a.pdf", FileSpec::Pdf(3))]);
    rig.act(|c| c.print());
    let saved = rig.world.saved_backs.last().cloned().flatten();
    assert!(saved.is_some());
    rig.act(|c| c.cancel_manual_duplex());
    assert_eq!(rig.world.saved_backs.last(), Some(&None));
}

// MARK: Certificates

#[test]
fn the_status_names_the_printer_then_the_task() {
    let mut core = Core::new(Startup {
        platform: Some(AppPlatform::Mac),
        ..Startup::default()
    });
    core.clear_task();
    assert_eq!(core.status_message(), "Looking for printers\u{2026}");

    let mut rig = Rig::demo();
    assert_eq!(rig.core.status_message(), "Demo Printer");
    rig.act(|c| c.start_task(PrintTask::Booklet));
    assert_eq!(
        rig.core.status_message(),
        "Ready for \u{201C}Booklet\u{201D}."
    );
    assert_eq!(rig.core.status(), "Ready \u{2014} Demo Printer");
}

// MARK: Reading the capabilities again

fn two_sided(core: &Core) -> Option<bool> {
    core.capabilities()
        .map(|c| c.sides_supported.iter().any(|s| s == "two-sided-long-edge"))
}

fn offline_then_back(platform: AppPlatform, states: &[QueueState]) -> Rig {
    let mut rig = Rig::quiet_with(platform, Startup::default());
    rig.world.queues = vec![queue("HP LaserJet", true, states)];
    rig.refresh();
    assert!(rig.core.capabilities().is_none());
    rig.world.queues = vec![queue("HP LaserJet", true, &[])];
    rig.world
        .capable
        .insert("HP LaserJet".into(), capabilities(true));
    rig.refresh();
    rig
}

#[test]
fn an_offline_queue_that_gave_no_capabilities_is_asked_again_when_it_is_back_on_the_phone() {
    let rig = offline_then_back(AppPlatform::Ios, &[QueueState::Offline]);
    assert_eq!(rig.world.capability_reads, 2);
    assert_eq!(two_sided(&rig.core), Some(true));
}

#[test]
fn a_queue_that_gave_no_capabilities_is_asked_again_on_the_mac() {
    let rig = offline_then_back(AppPlatform::Mac, &[QueueState::Offline]);
    assert_eq!(rig.world.capability_reads, 2);
    assert_eq!(two_sided(&rig.core), Some(true));
}

#[test]
fn a_printer_that_stopped_answering_during_the_read_is_asked_again_on_the_phone() {
    // The row is idle when the read begins; the read comes back empty.
    let mut rig = Rig::quiet_with(AppPlatform::Ios, Startup::default());
    rig.world.queues = vec![queue("HP LaserJet", true, &[])];
    rig.refresh();
    assert_eq!(rig.core.printers()[0].state, PrinterState::Idle);
    assert!(rig.core.capabilities().is_none());
    rig.world
        .capable
        .insert("HP LaserJet".into(), capabilities(true));
    rig.refresh();
    assert_eq!(rig.world.capability_reads, 2);
    assert_eq!(two_sided(&rig.core), Some(true));
}

#[test]
fn going_back_to_a_printer_already_read_takes_its_own_capabilities() {
    let mut rig = Rig::quiet();
    rig.world.queues = vec![
        queue("A", true, &[]),
        queue("B", false, &[]),
        queue("C", false, &[]),
    ];
    rig.world.capable.insert("A".into(), capabilities(true));
    rig.world.capable.insert("B".into(), capabilities(false));
    rig.refresh();

    rig.act(|c| c.select_printer("system:B"));
    assert_eq!(two_sided(&rig.core), Some(false));
    rig.act(|c| c.select_printer("system:A"));
    assert_eq!(two_sided(&rig.core), Some(true));
    rig.act(|c| c.select_printer("system:B"));
    assert_eq!(two_sided(&rig.core), Some(false));
    rig.act(|c| c.select_printer("system:C"));
    assert_eq!(two_sided(&rig.core), None);
    rig.act(|c| c.select_printer("system:A"));
    rig.act(|c| c.select_printer("system:C"));
    assert_eq!(two_sided(&rig.core), None);
}

#[test]
fn a_printer_that_went_away_plans_again_with_the_one_that_takes_its_place() {
    let mut rig = Rig::quiet();
    rig.world.queues = vec![queue("A", true, &[]), queue("B", false, &[])];
    rig.world.capable.insert("A".into(), capabilities(false));
    rig.world.capable.insert("B".into(), capabilities(true));
    rig.refresh();
    rig.act(|c| c.select_printer("system:B"));
    rig.edit(|s| {
        s.paper_id = "letter".into();
        s.sides = Sides::LongEdge;
    });
    rig.add(&[("a.pdf", FileSpec::Pdf(3))]);
    assert!(!rig.core.job_plan().unwrap().manual_duplex);

    rig.world.queues.pop();
    rig.refresh();
    assert_eq!(rig.core.selected_printer().unwrap().id, "system:A");
    assert!(rig.core.job_plan().unwrap().manual_duplex);
}

#[test]
fn a_notice_from_outside_keeps_the_sent_message_only_when_asked() {
    let mut rig = Rig::printing(1);
    rig.act(|c| c.print());
    assert!(rig.core.sent_message().is_some());

    rig.core
        .notice("Phone sync", "A file could not be read.", true);
    assert!(rig.core.error().unwrap().is_notice);
    assert!(rig.core.sent_message().is_some());

    rig.core.notice("Saved as PDF", "a.pdf", false);
    assert_eq!(rig.core.error().unwrap().title, "Saved as PDF");
    assert!(rig.core.sent_message().is_none());
}

#[test]
fn every_error_shown_counts_even_when_it_is_the_same_as_the_last() {
    let mut rig = Rig::quiet();
    let first = rig.core.errors_shown();
    assert_eq!(rig.core.error_detail_since(first), None);

    rig.core.show_error("Resume printer", "No access");
    assert_eq!(rig.core.error_detail_since(first), Some("No access"));

    let second = rig.core.errors_shown();
    rig.core.show_error("Resume printer", "No access");
    assert_eq!(rig.core.errors_shown(), second + 1);
    assert_eq!(rig.core.error_detail_since(second), Some("No access"));

    rig.core.dismiss_error();
    assert_eq!(rig.core.errors_shown(), second + 1);
    assert_eq!(rig.core.error_detail_since(rig.core.errors_shown()), None);
    rig.settle();
}

#[test]
fn a_row_is_updated_in_place() {
    let mut rig = Rig::quiet();
    rig.refresh();
    assert_eq!(ids(&rig.core), ["demo"]);
    rig.act(|c| c.set_demo_out_of_paper(true));
    assert_eq!(ids(&rig.core), ["demo"]);
    assert_eq!(rig.core.printers()[0].state, PrinterState::Stopped);
    assert_eq!(rig.core.printers()[0].problems[0].title, "Out of paper");
}

#[test]
fn the_system_and_network_lists_merge_into_one_row() {
    let mut rig = Rig::quiet();
    rig.with_queue("HP LaserJet", true, true);
    rig.world.services = vec![network_service("HP LaserJet Pro M404dn", &["192.168.1.20"])];
    rig.core.start_network();
    rig.refresh();
    assert_eq!(ids(&rig.core), ["system:HP LaserJet", "demo"]);
    assert!(rig.core.printers()[0].ipp_endpoint.is_some());
    assert_eq!(rig.core.printers()[0].route, PrinterRoute::System);
}

#[test]
fn a_network_printer_without_a_queue_is_a_row_of_its_own_and_takes_its_state_from_what_it_says() {
    let mut rig = Rig::quiet();
    rig.world.services = vec![network_service("Network Printer", &["192.168.1.30"])];
    let caps = lazy_ipp::capabilities::Capabilities {
        name: "Network Printer".into(),
        state: lazy_ipp::capabilities::PrinterState::Stopped,
        state_reasons: vec!["media-empty-error".into()],
        ..Default::default()
    };
    rig.world.net_answers.insert(
        "Network Printer".into(),
        answer(address("192.168.1.30"), Some(caps)),
    );
    rig.core.start_network();
    rig.refresh();
    rig.act(|c| c.refresh_network_status(false));

    assert_eq!(ids(&rig.core), [format!("ipp:{HP_UUID}"), "demo".into()]);
    let row = &rig.core.printers()[0];
    assert_eq!(row.route, PrinterRoute::Ipp);
    assert_eq!(row.problems[0].title, "Out of paper");
    assert_eq!(
        rig.core.selected_printer().unwrap().id,
        format!("ipp:{HP_UUID}")
    );
    assert_eq!(rig.core.capabilities().unwrap().name, "Network Printer");
}

#[test]
fn a_printer_is_printed_to_at_the_address_that_answered_its_read() {
    let mut rig = Rig::quiet();
    rig.world.services = vec![network_service(
        "Network Printer",
        &["192.168.1.30", "192.168.1.31"],
    )];
    rig.core.start_network();
    rig.refresh();
    let first = |r: &Rig| r.core.printers()[0].ipp_endpoint.clone().unwrap();
    assert_eq!(first(&rig).addresses[0], address("192.168.1.30"));

    rig.world.net_answers.insert(
        "Network Printer".into(),
        answer(address("192.168.1.31"), Some(Default::default())),
    );
    rig.act(|c| c.refresh_network_status(false));
    let endpoint = first(&rig);
    assert_eq!(endpoint.addresses[0], address("192.168.1.31"));
    assert_eq!(endpoint.addresses.len(), 2);
}

// MARK: A certificate

fn certificate_rig() -> (Rig, lazy_ipp::trust::CertificateError) {
    use lazy_ipp::trust::Verdict;
    let mut rig = Rig::quiet();
    rig.world.services = vec![network_service("Network Printer", &["192.168.1.30"])];
    let cert = certificate(Verdict::Changed, "Network Printer");
    let mut check = answer(address("192.168.1.30"), None);
    check.certificate = Some(cert.clone());
    rig.world
        .net_answers
        .insert("Network Printer".into(), check);
    rig.core.start_network();
    rig.refresh();
    (rig, cert)
}

#[test]
fn a_changed_certificate_is_asked_about_only_for_a_user_action() {
    let (mut rig, cert) = certificate_rig();
    rig.act(|c| c.refresh_network_status(false));
    rig.act(|c| c.refresh_network_status(false));
    // Read in the background: nobody is asked.
    assert!(rig.core.certificate_request().is_none());

    rig.act(|c| c.select_printer(&format!("ipp:{HP_UUID}")));
    let request = rig.core.certificate_request().unwrap().clone();
    assert_eq!(request.certificate, cert);
    assert_eq!(request.name, "Network Printer");
    assert_eq!(rig.world.trusted, 0);

    rig.act(|c| c.trust_certificate());
    assert!(rig.core.certificate_request().is_none());
    assert_eq!(rig.world.trusted, 1);
}

#[test]
fn declining_a_certificate_pins_nothing() {
    let (mut rig, _) = certificate_rig();
    rig.act(|c| c.select_printer(&format!("ipp:{HP_UUID}")));
    assert!(rig.core.certificate_request().is_some());
    rig.act(|c| c.decline_certificate());
    assert!(rig.core.certificate_request().is_none());
    assert_eq!(rig.world.trusted, 0);
}

#[test]
fn a_print_to_a_printer_with_a_new_certificate_waits_for_the_answer_and_goes_on_once_trusted() {
    use lazy_ipp::trust::Verdict;
    let mut rig = Rig::printing(1);
    rig.world.failure = Some(PassError::Certificate(certificate(
        Verdict::Unknown,
        "Test Printer",
    )));
    rig.act(|c| c.print());
    assert!(rig.core.certificate_request().is_some());
    assert!(rig.core.is_busy());

    rig.world.failure = None;
    rig.act(|c| c.trust_certificate());
    assert_eq!(rig.world.trusted, 1);
    assert_eq!(rig.core.jobs()[0].state, JobState::Done);
    assert_eq!(rig.world.passes.len(), 2);
    assert!(rig.core.error().is_none());
}

#[test]
fn a_print_to_a_printer_whose_certificate_is_not_trusted_fails() {
    use lazy_ipp::trust::Verdict;
    let mut rig = Rig::printing(1);
    rig.world.failure = Some(PassError::Certificate(certificate(
        Verdict::Changed,
        "Test Printer",
    )));
    rig.act(|c| c.print());
    assert!(rig.core.certificate_request().is_some());
    rig.act(|c| c.decline_certificate());
    assert_eq!(rig.core.jobs()[0].state, JobState::Failed);
    assert_eq!(rig.core.error().unwrap().title, "Certificate changed");
    assert_eq!(rig.world.trusted, 0);
}

// MARK: Two sides decided by the printer

fn rig_with_caps(platform: AppPlatform, duplex: bool) -> Rig {
    let mut rig = Rig::quiet_with(platform, Startup::default());
    rig.with_queue("HP LaserJet", true, duplex);
    rig
}

#[test]
fn a_document_is_two_sided_only_when_the_printer_can_turn_the_sheet() {
    let mut rig = rig_with_caps(AppPlatform::Mac, false);
    rig.refresh();
    rig.act(|c| c.start_task(PrintTask::Document));
    assert_eq!(rig.core.settings().sides, Sides::OneSided);

    rig.act(|c| c.select_printer("demo"));
    rig.edit(|s| s.sides = Sides::OneSided);
    rig.act(|c| c.start_task(PrintTask::Document));
    // The demo printer prints both sides.
    assert_eq!(rig.core.settings().sides, Sides::LongEdge);
}

#[test]
fn a_document_picked_before_the_printer_is_read_is_two_sided_once_it_is() {
    let mut rig = rig_with_caps(AppPlatform::Mac, true);
    rig.act(|c| c.start_task(PrintTask::Document));
    assert_eq!(rig.core.settings().sides, Sides::OneSided);
    rig.refresh();
    assert_eq!(rig.core.settings().sides, Sides::LongEdge);
}

#[test]
fn a_first_run_starts_in_the_document_task_and_leaving_it_is_kept() {
    let mut fresh = Core::new(Startup {
        platform: Some(AppPlatform::Mac),
        ..Startup::default()
    });
    assert_eq!(fresh.task(), Some(PrintTask::Document));
    assert_eq!(fresh.settings().sides, Sides::OneSided);
    let mut world = World {
        queues: vec![queue("HP LaserJet", true, &[])],
        ..World::default()
    };
    world
        .capable
        .insert("HP LaserJet".into(), capabilities(true));
    fresh.refresh_printers();
    drive(&mut fresh, &mut world);
    assert_eq!(fresh.settings().sides, Sides::LongEdge);

    fresh.clear_task();
    fresh.flush_settings();
    let json = fresh
        .take_effects()
        .into_iter()
        .rev()
        .find_map(|e| match e {
            Effect::SaveSettings { json, .. } => Some(json),
            _ => None,
        })
        .unwrap();
    let next = Core::new(Startup {
        settings_json: Some(json),
        platform: Some(AppPlatform::Mac),
        ..Startup::default()
    });
    assert!(!next.is_first_run());
    assert_eq!(next.task(), None);
    assert_eq!(next.settings().sides, Sides::LongEdge);
}

#[test]
fn sides_the_user_changed_before_the_printer_is_read_are_kept() {
    let mut rig = rig_with_caps(AppPlatform::Mac, true);
    rig.act(|c| c.start_task(PrintTask::Document));
    rig.edit(|s| s.sides = Sides::ShortEdge);
    rig.refresh();
    assert_eq!(rig.core.settings().sides, Sides::ShortEdge);
}

#[test]
fn sides_the_user_changed_and_changed_back_before_the_printer_is_read_are_kept() {
    let mut rig = rig_with_caps(AppPlatform::Mac, true);
    rig.act(|c| c.start_task(PrintTask::Document));
    rig.edit(|s| s.sides = Sides::LongEdge);
    rig.edit(|s| s.sides = Sides::OneSided);
    rig.refresh();
    assert_eq!(rig.core.settings().sides, Sides::OneSided);
}

#[test]
fn a_document_picked_before_any_printer_is_listed_follows_the_printer_that_appears() {
    let mut rig = Rig::quiet();
    rig.act(|c| c.start_task(PrintTask::Document));
    rig.refresh();
    assert_eq!(rig.core.settings().sides, Sides::OneSided);
    rig.with_queue("HP LaserJet", true, true);
    rig.refresh();
    assert_eq!(rig.core.selected_printer().unwrap().name, "HP LaserJet");
    assert_eq!(rig.core.settings().sides, Sides::LongEdge);
}

#[test]
fn a_document_picked_before_a_printer_that_cannot_turn_the_sheet_is_read_stays_one_sided() {
    let mut rig = rig_with_caps(AppPlatform::Mac, false);
    rig.act(|c| c.start_task(PrintTask::Document));
    rig.refresh();
    assert_eq!(rig.core.settings().sides, Sides::OneSided);
}

#[test]
fn the_demo_printers_switch_changes_the_sides_it_offers() {
    let mut rig = Rig::demo();
    assert_eq!(two_sided(&rig.core), Some(true));
    rig.act(|c| c.set_demo_duplex(false));
    assert_eq!(two_sided(&rig.core), Some(false));
}

#[test]
fn out_of_paper_on_the_demo_printer_shows_in_its_row_and_stops_the_job() {
    let mut rig = Rig::demo();
    rig.add(&[("a.pdf", FileSpec::Pdf(1))]);
    rig.act(|c| c.set_demo_out_of_paper(true));
    assert_eq!(rig.core.printers()[0].problems[0].title, "Out of paper");

    rig.act(|c| c.print());
    let error = rig.core.error().unwrap();
    assert_eq!(error.title, "Out of paper");
    assert!(error.suggests_troubleshooter);
    assert_eq!(rig.core.jobs()[0].state, JobState::Failed);
    assert!(
        rig.core
            .snapshot()
            .printers
            .iter()
            .any(|p| p.problems.iter().any(|q| q.title == "Out of paper"))
    );
    assert_eq!(rig.world.demo_flags.last(), Some(&(true, true)));

    rig.act(|c| c.set_demo_out_of_paper(false));
    rig.act(|c| c.print());
    assert_eq!(rig.core.jobs()[0].state, JobState::Done);
    assert!(rig.core.printers()[0].problems.is_empty());
}

// MARK: Backs waiting across a restart, and the check

fn phone_manual() -> Rig {
    let mut rig = Rig::quiet_with(AppPlatform::Ios, Startup::default());
    rig.with_queue("Test Printer", true, false);
    rig.refresh();
    rig.edit(|s| {
        s.paper_id = "letter".into();
        s.sides = Sides::LongEdge;
    });
    rig
}

#[test]
fn backs_waiting_come_back_on_the_phone_after_the_app_is_ended() {
    let mut rig = phone_manual();
    rig.add(&[("a.pdf", FileSpec::Pdf(3))]);
    rig.act(|c| c.print());
    assert_eq!(rig.core.duplex_card().unwrap().step, DuplexStep::Reload);
    assert!(rig.world.saved_backs.last().unwrap().is_some());

    rig.restart(AppPlatform::Ios);
    rig.refresh();
    rig.act(|c| c.restore_backs());
    assert_eq!(rig.core.duplex_card().unwrap().step, DuplexStep::Reload);
    assert_eq!(rig.core.jobs()[0].state, JobState::NeedsUser);
    rig.act(|c| c.print_backs());
    assert!(rig.core.duplex_card().is_none());
    let passes: Vec<usize> = rig.world.passes.iter().map(|p| p.1).collect();
    assert_eq!(passes, [0, 1]);
    assert_eq!(rig.world.saved_backs.last(), Some(&None));
}

#[test]
fn backs_waiting_of_a_text_document_are_laid_out_on_the_paper_of_the_fronts() {
    let mut rig = phone_manual();
    rig.edit(|s| s.paper_id = "a5".into());
    rig.add(&[("Notes.txt", FileSpec::Text)]);
    rig.act(|c| c.print());

    rig.restart(AppPlatform::Ios);
    rig.refresh();
    rig.act(|c| c.restore_backs());
    rig.act(|c| c.print_backs());

    let a5 = lazyprint_paper::points_of(Some("a5")).unwrap();
    let fronts = &rig.world.passes[0].0.documents[0].loaded.pages;
    let backs = &rig.world.passes[1].0.documents[0].loaded.pages;
    assert!(fronts.iter().all(|p| *p == a5));
    assert_eq!(backs, fronts);
}

#[test]
fn backs_waiting_keep_the_reverse_order_and_page_selection_across_a_restore() {
    let mut rig = phone_manual();
    rig.edit(|s| {
        s.reverse_order = true;
        s.page_selection = lazyprint_layout::PageSelection::All;
    });
    rig.add(&[("a.pdf", FileSpec::Pdf(6))]);
    rig.act(|c| c.print());
    let saved =
        PendingBacks::from_json(rig.world.saved_backs.last().unwrap().as_deref().unwrap()).unwrap();
    assert!(saved.reverse_order);
    assert_eq!(saved.page_selection, lazyprint_layout::PageSelection::All);

    rig.restart(AppPlatform::Ios);
    rig.refresh();
    rig.act(|c| c.restore_backs());
    rig.act(|c| c.print_backs());

    let pages = |pass: usize| -> Vec<usize> {
        rig.world.passes[pass]
            .0
            .plan
            .plan
            .sheets
            .iter()
            .map(|s| s.front.placements[0].page.index)
            .collect()
    };
    assert_eq!(pages(1), pages(0));
    assert!(rig.world.passes[1].0.settings.reverse_order);
}

#[test]
fn print_is_off_when_the_even_pages_of_one_page_are_asked() {
    let mut rig = Rig::quiet_with(AppPlatform::Ios, Startup::default());
    rig.with_queue("Test Printer", true, true);
    rig.refresh();
    rig.add(&[("a.pdf", FileSpec::Pdf(1))]);
    assert!(rig.core.can_print());
    rig.edit(|s| s.page_selection = lazyprint_layout::PageSelection::Even);
    assert_eq!(
        rig.core.print_disabled_reason().as_deref(),
        Some(NO_PAGES_REASON)
    );
}

#[test]
fn backs_waiting_are_not_restored_when_a_file_is_gone() {
    let mut rig = phone_manual();
    rig.add(&[("a.pdf", FileSpec::Pdf(3))]);
    rig.act(|c| c.print());
    rig.world.files.remove("a.pdf");

    rig.restart(AppPlatform::Ios);
    rig.refresh();
    rig.act(|c| c.restore_backs());
    assert!(rig.core.duplex_card().is_none());
    assert_eq!(rig.world.saved_backs.last(), Some(&None));
}

#[test]
fn the_check_asks_with_one_sheet_and_the_card_says_how_to_reload() {
    let mut rig = Rig::manual();
    rig.act(|c| c.print());
    rig.act(|c| c.check_duplex());
    assert_eq!(rig.core.duplex_card().unwrap().step, DuplexStep::CheckBack);
    assert_eq!(rig.core.duplex_title(), "Check with one sheet");
    assert_eq!(
        rig.core.duplex_card().unwrap().text,
        "Take the 1 printed sheet out. Turn the stack over and put it back in the tray, top edge first."
    );
    rig.act(|c| c.print_check_back());
    let kinds: Vec<JobKind> = rig.world.passes.iter().map(|p| p.0.kind).collect();
    assert_eq!(
        kinds,
        [
            JobKind::Documents,
            JobKind::CheckFront,
            JobKind::CheckBack { turned: false }
        ]
    );
}

#[test]
fn opposite_arrows_turn_the_backs_from_then_on_and_the_lesson_is_kept() {
    let mut rig = Rig::manual();
    rig.act(|c| c.print());
    rig.act(|c| c.check_duplex());
    rig.act(|c| c.print_check_back());
    rig.act(|c| c.answer_duplex_check(lazyprint_layout::DuplexCheckAnswer::OppositeEdges));
    assert_eq!(rig.core.duplex_card().unwrap().step, DuplexStep::Reload);
    rig.act(|c| c.print_backs());
    let backs = rig.world.passes.last().unwrap();
    assert_eq!(backs.1, 1);
    // Sheet 1's back holds page 2, turned until the check said the printer does it.
    assert_eq!(backs.0.plan.passes[1].sides[0].placements[0].turns, 2);

    rig.restart(AppPlatform::Mac);
    rig.refresh();
    let prefs = rig.core.selected_prefs();
    assert!(prefs.paper_path.turn_backs);
    assert!(prefs.paper_path.checked);
}

#[test]
fn both_numbers_on_one_side_change_how_the_stack_goes_back_and_ask_to_check_again() {
    let mut rig = Rig::manual();
    rig.act(|c| c.print());
    rig.act(|c| c.check_duplex());
    rig.act(|c| c.print_check_back());
    rig.act(|c| c.answer_duplex_check(lazyprint_layout::DuplexCheckAnswer::BothOnOneSide));
    let card = rig.core.duplex_card().unwrap();
    assert_eq!(card.step, DuplexStep::Reload);
    assert_eq!(
        card.text,
        "Put the stack back in the tray as it is, top edge first."
    );
    assert!(!rig.core.selected_prefs().paper_path.checked);
    rig.act(|c| c.print_backs());
    // Reloaded as it lies, the last sheet is on top: the backs go in reverse, a blank one marked.
    let pass = &rig.world.passes.last().unwrap().0.plan.passes[1];
    assert_eq!(pass.marked, [0]);
}

#[test]
fn the_status_follows_the_two_sided_check() {
    let mut rig = Rig::manual();
    rig.act(|c| c.print());
    rig.act(|c| c.check_duplex());
    assert_eq!(rig.core.duplex_card().unwrap().step, DuplexStep::CheckBack);
    assert_eq!(rig.core.status_message(), rig.core.duplex_title());
}

#[test]
fn a_pass_stopped_by_the_system_leaves_the_backs_card_up_and_names_the_check() {
    let mut rig = Rig::manual();
    rig.act(|c| c.print());
    rig.world.hold_passes = true;
    rig.act(|c| c.print_backs());
    let id = rig.job_id();
    rig.act(|c| c.handle(Event::BackgroundExpired { job_id: id }));
    rig.end_pass(PassOutcome::Canceled);
    assert_eq!(rig.core.duplex_card().unwrap().step, DuplexStep::Reload);
    assert_eq!(rig.core.error().unwrap().detail, BACKGROUND_EXPIRED_BACKS);

    rig.act(|c| c.check_duplex());
    let id = rig.job_id();
    rig.act(|c| c.handle(Event::BackgroundExpired { job_id: id }));
    rig.end_pass(PassOutcome::Canceled);
    assert_eq!(rig.core.error().unwrap().detail, BACKGROUND_EXPIRED_CHECK);
}

// MARK: Cases from the Windows view model tests

#[test]
fn an_unavailable_task_does_nothing() {
    let mut rig = Rig::quiet();
    rig.act(|c| c.start_task(PrintTask::ScanAndPrint));
    assert!(!rig.world.opened_scan);
    assert_eq!(rig.core.task(), None);
}

#[test]
fn the_test_page_on_the_demo_printer_says_what_was_sent() {
    let mut rig = Rig::demo();
    rig.act(|c| c.print_test_page());
    assert_eq!(rig.world.passes.len(), 1);
    assert_eq!(rig.last_job().printer.id, "demo");
    assert_eq!(rig.core.task(), None);
    assert_eq!(
        rig.core.sent_message(),
        Some("Sent 1 sheet to Demo Printer")
    );
}

#[test]
fn the_chosen_printer_is_remembered() {
    let mut rig = Rig::quiet();
    rig.with_queue("HP LaserJet", false, true);
    rig.refresh();
    rig.act(|c| c.select_printer("system:HP LaserJet"));
    assert_eq!(
        rig.core.settings().printer_id.as_deref(),
        Some("system:HP LaserJet")
    );
}

#[test]
fn every_file_that_cannot_be_read_is_named_and_a_long_list_is_cut() {
    let mut rig = Rig::quiet();
    rig.add(&[
        ("a.bad", FileSpec::Bad),
        ("b.bad", FileSpec::Bad),
        ("c.bad", FileSpec::Bad),
        ("d.bad", FileSpec::Bad),
        ("e.bad", FileSpec::Bad),
        ("f.pdf", FileSpec::Pdf(1)),
    ]);
    assert_eq!(rig.core.documents().len(), 1);
    let detail = rig.core.error().unwrap().detail.clone();
    let lines: Vec<&str> = detail.split('\n').collect();
    assert_eq!(lines.len(), 4);
    assert!(lines[0].starts_with("a.bad: "));
    assert!(lines[2].starts_with("c.bad: "));
    assert_eq!(lines[3], "and 2 more");
}

#[test]
fn the_default_standing_in_for_a_gone_printer_does_not_take_its_paper() {
    let mut rig = Rig::quiet();
    rig.with_queue("HP LaserJet", true, true);
    rig.with_queue("Brother", false, true);
    rig.refresh();
    rig.act(|c| c.select_printer("system:HP LaserJet"));
    rig.edit(|s| s.paper_id = "a5".into());
    rig.act(|c| c.select_printer("system:Brother"));
    rig.world.queues.pop();
    rig.refresh();

    rig.edit(|s| s.paper_id = "legal".into());
    rig.act(|c| c.select_printer("system:HP LaserJet"));
    assert_eq!(rig.core.settings().paper_id, "a5");
}

#[test]
fn a_text_document_is_laid_out_on_the_chosen_paper() {
    let mut rig = Rig::quiet();
    rig.refresh();
    rig.edit(|s| s.paper_id = "letter".into());
    rig.add(&[("a.txt", FileSpec::Text), ("b.pdf", FileSpec::Pdf(1))]);
    let letter = lazyprint_paper::points_of(Some("letter")).unwrap();
    assert_eq!(rig.core.documents()[0].loaded.pages[0], letter);

    rig.edit(|s| s.paper_id = "a5".into());
    let a5 = lazyprint_paper::points_of(Some("a5")).unwrap();
    assert!(
        rig.core.documents()[0]
            .loaded
            .pages
            .iter()
            .all(|p| *p == a5)
    );
    assert_eq!(rig.core.documents()[1].loaded.pages[0], LETTER);
    assert_eq!(
        rig.core.job_plan().unwrap().plan.sheets[0].front.placements[0]
            .page
            .size,
        a5
    );
}

#[test]
fn lazy_scan_found_after_startup_makes_scan_and_print_available() {
    let mut rig = Rig::quiet();
    assert!(rig.core.task_availability(PrintTask::ScanAndPrint).is_err());
    let before = rig.core.snapshot().revision;

    rig.act(|c| c.set_lazy_scan_installed(true));

    assert!(rig.core.task_availability(PrintTask::ScanAndPrint).is_ok());
    assert!(rig.core.snapshot().revision > before);
}
