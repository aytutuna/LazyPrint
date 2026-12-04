//! The files to print: opening them, locked PDFs, order, turning, and the backs kept from the last run.

use crate::core::{Batch, Core, LoadPurpose, Restore, file_name};
use crate::events::{Effect, Timer};
use crate::jobs::{JobInputs, ManualRun};
use crate::pending::PendingBacks;
use crate::text;
use crate::types::*;
use lazyprint_jobs::JobState;

impl Core {
    // MARK: Adding files

    /// Opens files and adds their documents. While a job runs they wait and are added when it ends. `not_added` are
    /// files the caller could not even try, with the reason, reported with the ones that fail here.
    pub fn add_files(&mut self, paths: Vec<String>, not_added: Vec<(String, String)>) {
        self.revision += 1;
        if self.is_busy || self.manual.is_some() {
            self.queued_files.push((paths, not_added));
            self.show_notice(text::FILES_QUEUED_TITLE, text::FILES_QUEUED);
            return;
        }
        self.queue_batch(paths, not_added);
    }

    fn queue_batch(&mut self, paths: Vec<String>, also_not_added: Vec<(String, String)>) {
        let paper = self.sheet_of(&self.settings.paper_id.clone());
        self.batches.push_back(Batch {
            paper,
            results: vec![None; paths.len()],
            requests: Vec::new(),
            paths,
            also_not_added,
        });
        self.start_next_batch();
    }

    /// One batch is opened at a time, so the documents come in the order the files came.
    fn start_next_batch(&mut self) {
        while self.active_batch.is_none() {
            let Some(mut batch) = self.batches.pop_front() else {
                return;
            };
            if batch.paths.is_empty() {
                self.finish_batch(batch);
                continue;
            }
            let paper = self.sheet_of(&self.settings.paper_id.clone());
            batch.paper = paper;
            for (index, path) in batch.paths.clone().into_iter().enumerate() {
                let request = self.new_id();
                batch.requests.push(request);
                self.loads.insert(request, LoadPurpose::Batch(index));
                self.out.push(Effect::LoadFile {
                    request,
                    path,
                    password: None,
                    paper,
                });
            }
            self.active_batch = Some(batch);
        }
    }

    /// Files that came while a job held the documents go in once it ends.
    pub(crate) fn add_queued_files(&mut self) {
        if self.queued_files.is_empty() || self.is_busy || self.manual.is_some() {
            return;
        }
        let waiting = std::mem::take(&mut self.queued_files);
        if self
            .error
            .as_ref()
            .is_some_and(|e| e.title == text::FILES_QUEUED_TITLE)
        {
            self.dismiss_error();
        }
        for (paths, not_added) in waiting {
            self.queue_batch(paths, not_added);
        }
    }

    /// The platform is copying or downloading files into the app; the Add files menus wait for it.
    pub fn begin_adding_files(&mut self) {
        self.revision += 1;
        self.adding_external += 1;
    }

    pub fn end_adding_files(&mut self) {
        self.revision += 1;
        self.adding_external = self.adding_external.saturating_sub(1);
    }

    pub(crate) fn file_loaded(&mut self, request: u64, result: Result<Loaded, LoadError>) {
        match self.loads.remove(&request) {
            Some(LoadPurpose::Batch(index)) => {
                let done = match &mut self.active_batch {
                    Some(batch) => {
                        batch.results[index] = Some(result);
                        batch.results.iter().all(Option::is_some)
                    }
                    None => false,
                };
                if done && let Some(batch) = self.active_batch.take() {
                    self.finish_batch(batch);
                    self.start_next_batch();
                }
            }
            Some(LoadPurpose::Unlock(path, paper)) => self.unlocked(&path, paper, result),
            Some(LoadPurpose::Restore(index)) => {
                if let Some(restore) = &mut self.restore {
                    restore.results[index] = Some(result);
                }
                self.finish_restore(false);
            }
            None => {}
        }
    }

    /// A text document is on the paper it was asked to be laid out on, which may not be the paper chosen by now.
    fn make_document(
        &mut self,
        path: &str,
        paper: lazyprint_layout::LayoutSize,
        loaded: Loaded,
    ) -> Document {
        Document {
            id: self.new_id(),
            path: path.into(),
            loaded: loaded.document,
            laid_on: loaded.relayable.then_some(paper),
        }
    }

    fn finish_batch(&mut self, batch: Batch) {
        let mut failed = Vec::new();
        let mut locked = Vec::new();
        for (path, result) in batch.paths.iter().zip(batch.results) {
            match result {
                Some(Ok(loaded)) => {
                    let document = self.make_document(path, batch.paper, loaded);
                    self.documents.push(document);
                }
                Some(Err(LoadError::Locked)) => locked.push(path.clone()),
                Some(Err(LoadError::Unreadable(reason))) => failed.push((file_name(path), reason)),
                None => {}
            }
        }
        let mut not_added = batch.also_not_added;
        not_added.extend(failed);
        if !not_added.is_empty() {
            self.report_not_added(&not_added);
        }
        self.replan();
        for path in locked {
            if !self.locked_files.contains(&path) {
                self.locked_files.push(path);
            }
        }
        self.ask_next_password();
    }

    /// The first three files that were not added, one to a line, and how many more there were.
    pub fn report_not_added(&mut self, failed: &[(String, String)]) {
        self.revision += 1;
        let shown = 3;
        let mut lines: Vec<String> = failed
            .iter()
            .take(shown)
            .map(|(name, reason)| format!("{name}: {reason}"))
            .collect();
        if failed.len() > shown {
            lines.push(format!("and {} more", failed.len() - shown));
        }
        self.show_failure("Not added", &lines.join("\n"), None, false, false);
    }

    /// Files that never arrived, by name.
    pub fn report_unreadable(&mut self, names: &[&str]) {
        self.revision += 1;
        let failed: Vec<(String, String)> = names
            .iter()
            .map(|n| (n.to_string(), text::UNREADABLE.to_string()))
            .collect();
        self.report_not_added(&failed);
    }

    // MARK: Locked files

    pub(crate) fn ask_next_password(&mut self) {
        if self.password_request.is_some() {
            return;
        }
        if let Some(path) = self.locked_files.first() {
            self.password_request = Some(PasswordRequest {
                name: file_name(path),
                wrong: false,
            });
        }
    }

    /// The password typed for the first locked file.
    pub fn submit_password(&mut self, password: &str) {
        self.revision += 1;
        let Some(path) = self.locked_files.first().cloned() else {
            return;
        };
        self.password_request = None;
        let request = self.new_id();
        let paper = self.sheet_of(&self.settings.paper_id.clone());
        self.loads
            .insert(request, LoadPurpose::Unlock(path.clone(), paper));
        self.out.push(Effect::LoadFile {
            request,
            path,
            password: Some(password.into()),
            paper,
        });
    }

    fn unlocked(
        &mut self,
        path: &str,
        paper: lazyprint_layout::LayoutSize,
        result: Result<Loaded, LoadError>,
    ) {
        self.password_request = None;
        match result {
            Ok(loaded) => {
                let document = self.make_document(path, paper, loaded);
                self.locked_files.retain(|p| p != path);
                self.documents.push(document);
                self.replan();
            }
            Err(LoadError::Locked) => {
                self.password_request = Some(PasswordRequest {
                    name: file_name(path),
                    wrong: true,
                });
                return;
            }
            Err(LoadError::Unreadable(reason)) => {
                self.locked_files.retain(|p| p != path);
                self.report_not_added(&[(file_name(path), reason)]);
            }
        }
        self.ask_next_password();
    }

    /// The file is left out; the next question waits for the note about it to go away.
    pub fn skip_password(&mut self) {
        self.revision += 1;
        if self.locked_files.is_empty() {
            return;
        }
        let path = self.locked_files.remove(0);
        self.password_request = None;
        self.show_notice("Left out", &text::password_left_out(&file_name(&path)));
        self.out.push(Effect::StartTimer {
            timer: Timer::NextPassword,
            millis: 400,
        });
    }

    // MARK: Order and turning

    pub fn remove(&mut self, index: usize) {
        self.revision += 1;
        if self.is_busy || index >= self.documents.len() {
            return;
        }
        self.documents.remove(index);
        if self.documents.is_empty() {
            self.page_range.clear();
        }
        self.replan();
    }

    /// Moves a document up (negative) or down in the list.
    pub fn move_document(&mut self, index: usize, offset: i32) {
        self.revision += 1;
        let target = index as i64 + i64::from(offset);
        if self.is_busy
            || index >= self.documents.len()
            || target < 0
            || target as usize >= self.documents.len()
            || target as usize == index
        {
            return;
        }
        let document = self.documents.remove(index);
        self.documents.insert(target as usize, document);
        self.replan();
    }

    pub fn can_turn(&self) -> bool {
        !self.is_busy && !self.is_adding_files() && self.manual.is_none()
    }

    /// The pages shown on the given sides, once each.
    fn pages_on(&self, sides: &[usize]) -> Vec<(usize, usize)> {
        let Some(plan) = &self.job_plan else {
            return Vec::new();
        };
        let all: Vec<&lazyprint_layout::SheetSide> = plan
            .plan
            .sheets
            .iter()
            .flat_map(|s| std::iter::once(&s.front).chain(s.back.as_ref()))
            .collect();
        let mut pages = Vec::new();
        for &side in sides {
            for placement in all.get(side).map_or(&[][..], |s| &s.placements[..]) {
                let key = (placement.page.document, placement.page.index);
                if !pages.contains(&key) {
                    pages.push(key);
                }
            }
        }
        pages
    }

    pub fn can_turn_pages(&self, sides: &[usize]) -> bool {
        self.can_turn() && !self.pages_on(sides).is_empty()
    }

    /// Turns a whole file a quarter turn clockwise (negative: anticlockwise).
    pub fn turn(&mut self, index: usize, quarter: i32) {
        self.revision += 1;
        if !self.can_turn() || index >= self.documents.len() {
            return;
        }
        let turned = self.documents[index].loaded.turned(None, quarter);
        self.documents[index].loaded = turned;
        self.replan();
    }

    /// Turns the pages shown on `sides`, and stays on the side that holds the first of them.
    pub fn turn_pages(&mut self, sides: &[usize], quarter: i32) {
        self.revision += 1;
        let pages: Vec<(usize, usize)> = self
            .pages_on(sides)
            .into_iter()
            .filter(|(d, _)| *d < self.documents.len())
            .collect();
        let Some(&first) = pages.first() else {
            return;
        };
        if !self.can_turn() {
            return;
        }
        for (document, page) in pages {
            let turned = self.documents[document].loaded.turned(Some(page), quarter);
            self.documents[document].loaded = turned;
        }
        self.replan();
        let Some(plan) = &self.job_plan else {
            return;
        };
        let holder = plan
            .plan
            .sheets
            .iter()
            .flat_map(|s| std::iter::once(&s.front).chain(s.back.as_ref()))
            .position(|side| {
                side.placements
                    .iter()
                    .any(|p| (p.page.document, p.page.index) == first)
            });
        if let Some(holder) = holder {
            self.preview_side = holder;
        }
    }

    /// A layout came back. It counts only if it is for the paper the document was last asked about; an older answer,
    /// or one for a document that has gone, is dropped. Another paper chosen meanwhile is asked for again.
    pub(crate) fn relaid(
        &mut self,
        document: u64,
        paper: lazyprint_layout::LayoutSize,
        loaded: Option<Loaded>,
    ) {
        if self.relays.get(&document) != Some(&paper) {
            return;
        }
        self.relays.remove(&document);
        let Some(found) = self.documents.iter_mut().find(|d| d.id == document) else {
            return;
        };
        found.laid_on = Some(paper);
        match loaded {
            Some(loaded) => {
                let turns = std::mem::take(&mut found.loaded.turns);
                found.loaded = loaded.document;
                if turns.len() == found.loaded.pages.len() {
                    found.loaded.turns = turns;
                }
            }
            None => {
                let name = found.loaded.name.clone();
                self.show_error(
                    "Not laid out",
                    &format!("{name} could not be set on the new paper."),
                );
            }
        }
        self.replan();
    }

    /// Stops opening the files being opened now, and the batches already waiting behind them; none of those files are
    /// added. A password being tried is given up quietly and its file is left out. Files added after this load as usual.
    pub fn cancel_load(&mut self) {
        self.revision += 1;
        self.batches.clear();
        if let Some(batch) = self.active_batch.take() {
            for request in batch.requests {
                self.loads.remove(&request);
            }
        }
        let unlocking: Vec<u64> = self
            .loads
            .iter()
            .filter(|(_, purpose)| matches!(purpose, LoadPurpose::Unlock(..)))
            .map(|(request, _)| *request)
            .collect();
        for request in unlocking {
            if let Some(LoadPurpose::Unlock(path, _)) = self.loads.remove(&request) {
                self.locked_files.retain(|p| *p != path);
            }
        }
        self.ask_next_password();
    }

    // MARK: Backs kept from the last run

    pub(crate) fn restore_from(&mut self, json: &str) {
        self.pending_backs = PendingBacks::from_json(json);
    }

    /// At launch: the card for a job whose backs were waiting when the app ended, if its files are still there and
    /// its printer turns up. The backs are always the next pass; a check sheet in between starts over.
    pub fn restore_backs(&mut self) {
        self.revision += 1;
        if self.manual.is_some() || self.is_busy || self.restore.is_some() {
            return;
        }
        let Some(saved) = self.pending_backs.take() else {
            return;
        };
        if saved.paths.is_empty() {
            self.out.push(Effect::SavePendingBacks { json: None });
            return;
        }
        let paper = self.sheet_of(&saved.settings.paper_id);
        let mut restore = Restore {
            paper,
            results: vec![None; saved.paths.len()],
            paths: saved.paths.clone(),
            saved,
            waiting_for_printer: false,
            started_wait: false,
        };
        for (index, path) in restore.paths.clone().into_iter().enumerate() {
            let request = self.new_id();
            self.loads.insert(request, LoadPurpose::Restore(index));
            self.out.push(Effect::LoadFile {
                request,
                path,
                password: None,
                paper,
            });
        }
        restore.waiting_for_printer = false;
        self.restore = Some(restore);
    }

    /// Makes the card once the files are open and the printer is read. `give_up`: the printer has had its time.
    pub(crate) fn finish_restore(&mut self, give_up: bool) {
        let Some(restore) = &self.restore else {
            return;
        };
        if !restore.results.iter().all(Option::is_some) {
            return;
        }
        // The user may have started a job while the files opened; that job keeps the saved file.
        if self.manual.is_some() || self.is_busy {
            self.restore = None;
            return;
        }
        let printer = self
            .printers
            .iter()
            .find(|p| p.id == restore.saved.printer_id)
            .cloned();
        let known = printer
            .as_ref()
            .is_some_and(|p| self.caps_by_id.contains_key(&p.id));
        if !known && !give_up {
            let first_wait = !restore.started_wait;
            if let Some(restore) = &mut self.restore {
                restore.waiting_for_printer = true;
                restore.started_wait = true;
            }
            if first_wait {
                self.out.push(Effect::StartTimer {
                    timer: Timer::RestoreGiveUp,
                    millis: 10_000,
                });
            }
            return;
        }
        let Some(restore) = self.restore.take() else {
            return;
        };
        let mut opened = Vec::new();
        let mut all_opened = true;
        for (path, result) in restore.paths.iter().zip(restore.results) {
            match result {
                Some(Ok(loaded)) => opened.push((path.clone(), loaded)),
                _ => all_opened = false,
            }
        }
        let Some(printer) = printer.filter(|_| all_opened && !opened.is_empty()) else {
            self.out.push(Effect::SavePendingBacks { json: None });
            return;
        };
        let mut settings = restore.saved.settings.clone();
        settings.page_selection = restore.saved.page_selection;
        settings.reverse_order = restore.saved.reverse_order;
        let paper = restore.paper;
        let saved_turns: std::collections::HashMap<String, Vec<u8>> = restore
            .saved
            .paths
            .iter()
            .cloned()
            .zip(restore.saved.turns.iter().cloned())
            .collect();
        let documents: Vec<Document> = opened
            .into_iter()
            .map(|(path, loaded)| {
                let laid_on = loaded.relayable.then_some(paper);
                let mut loaded = loaded;
                if let Some(turns) = saved_turns.get(&path)
                    && turns.len() == loaded.document.pages.len()
                {
                    loaded.document.turns = turns.clone();
                }
                Document {
                    id: self.new_id(),
                    path,
                    loaded: loaded.document,
                    laid_on,
                }
            })
            .collect();
        let name = documents[0].loaded.name.clone();
        let inputs = JobInputs {
            capabilities: self.caps_by_id.get(&printer.id).cloned(),
            printer,
            settings,
            documents,
            range: restore.saved.range.clone(),
            name,
        };
        let id = self.new_job_id();
        let job = self.sheet_job(&inputs, &id);
        if !job.plan.manual_duplex {
            self.out.push(Effect::SavePendingBacks { json: None });
            return;
        }
        self.add_record(&job);
        self.set_manual(Some(ManualRun {
            inputs,
            job,
            record_id: id.clone(),
            step: DuplexStep::Reload,
        }));
        self.set_job(&id, JobState::NeedsUser, Some(text::LOAD_BACKS.into()));
        self.status_override = Some(text::LOAD_BACKS.into());
    }
}
