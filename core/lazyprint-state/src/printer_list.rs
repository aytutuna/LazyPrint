//! The printer list, what the printer in use can do, and the network.

use crate::core::{Core, ReadBatch};
use crate::events::Effect;
use crate::printers::{merge, refresh};
use crate::text;
use crate::types::*;
use lazy_ipp::address::PrinterAddress;
use lazy_ipp::capabilities::Capabilities;
use lazy_ipp::endpoint::Service;
use lazy_ipp::problems::describe;
use lazyprint_settings::AppPlatform;
use std::collections::{HashMap, HashSet};

fn same_addresses(a: &[PrinterAddress], b: &[PrinterAddress]) -> bool {
    a.len() == b.len() && a.iter().all(|x| b.contains(x))
}

/// The capabilities of the demo printer: it prints both sides while its switch says so.
pub(crate) fn demo_capabilities(duplex: bool) -> Capabilities {
    let mut caps = Capabilities {
        name: DEMO_NAME.into(),
        ..Capabilities::default()
    };
    caps.sides_supported = if duplex {
        vec![
            "one-sided".into(),
            "two-sided-long-edge".into(),
            "two-sided-short-edge".into(),
        ]
    } else {
        vec!["one-sided".into()]
    };
    caps.print_color_modes_supported = vec!["color".into(), "monochrome".into()];
    caps.copies_supported = (1, 99);
    caps.multiple_document_handling_supported = vec!["separate-documents-collated-copies".into()];
    caps
}

/// The IPP printer's papers, which an iPhone queue can only guess at.
fn use_listed_papers(own: &mut Capabilities, ipp: &Capabilities, platform: AppPlatform) -> bool {
    if platform != AppPlatform::Ios || ipp.media.listed().is_empty() || own.media == ipp.media {
        return false;
    }
    own.media = ipp.media.clone();
    true
}

pub(crate) fn queue_of(printer_id: &str) -> Option<&str> {
    printer_id.strip_prefix("system:")
}

impl Core {
    // MARK: The list

    /// The printer in use: the one chosen, else the system's default printer, else the first printer found. The demo
    /// printer is used only when it is the one chosen. A chosen printer that has gone away is not used.
    pub fn selected_printer(&self) -> Option<&PrinterInfo> {
        if self.missing_printer().is_some() {
            return None;
        }
        self.printers
            .iter()
            .find(|p| Some(&p.id) == self.settings.printer_id.as_ref())
            .or_else(|| self.printers.iter().find(|p| p.is_default))
            .or_else(|| self.printers.iter().find(|p| p.route != PrinterRoute::Demo))
    }

    /// The chosen printer when it is not listed: it stays the chosen one until it is found or another is picked, and
    /// nothing is printed to the default printer meanwhile. On the iPhone that holds whenever it is not listed; on
    /// Windows and the Mac only until it has been listed once, since a printer that was there and went away is
    /// replaced by the default.
    pub(crate) fn missing_printer(&self) -> Option<String> {
        let id = self.settings.printer_id.as_ref()?;
        if self.printers.iter().any(|p| &p.id == id) {
            return None;
        }
        if self.platform != AppPlatform::Ios && self.seen_printers.contains(id) {
            return None;
        }
        Some(
            queue_of(id)
                .map(String::from)
                .or_else(|| self.settings.printer_name.clone())
                .unwrap_or_else(|| "your printer".into()),
        )
    }

    pub fn missing_printer_message(&self) -> Option<String> {
        self.missing_printer().map(|name| {
            if self.printer_search_over {
                text::printer_not_found(&name)
            } else {
                text::looking_for(&name)
            }
        })
    }

    pub fn has_real_printers(&self) -> bool {
        self.printers.iter().any(|p| p.route != PrinterRoute::Demo)
    }

    /// Reads the system's queues again and rebuilds the list when something changed. A call that comes while a read
    /// runs does not wait for it, but the read is run once more when it ends.
    pub fn refresh_printers(&mut self) {
        self.revision += 1;
        if self.refreshing {
            self.refresh_again = true;
            return;
        }
        self.refreshing = true;
        self.out.push(Effect::ReadQueues);
    }

    /// The queues as read; none when the read failed, which leaves the last list as it was.
    pub(crate) fn queues_read(&mut self, queues: Option<Vec<SystemQueue>>) {
        if !self.refreshing {
            return;
        }
        if let Some(queues) = queues {
            self.queues = queues;
            self.printers_read = true;
        }
        self.rebuild_printers();
        if self
            .printers
            .iter()
            .any(|p| p.ipp_endpoint.is_some() && !self.ipp_reads.contains_key(&p.id))
        {
            self.refresh_network_status(true);
        }
        if self.refresh_again {
            self.refresh_again = false;
            self.out.push(Effect::ReadQueues);
            return;
        }
        self.refreshing = false;
        self.load_capabilities();
        self.finish_restore(false);
    }

    /// The rows from the queues and the network printers read last, with the demo printer as it is now.
    pub(crate) fn rebuild_printers(&mut self) {
        let merged: Vec<PrinterInfo> = merge(&self.queues, &self.network_services)
            .into_iter()
            .map(|row| self.with_network_state(self.with_demo_state(row)))
            .collect();
        if merged == self.printers {
            return;
        }
        let ids: HashSet<String> = merged.iter().map(|p| p.id.clone()).collect();
        self.seen_printers.extend(ids.iter().cloned());
        self.printers = merged;
        self.caps_by_id.retain(|id, _| ids.contains(id));
        self.caps_asked.retain(|id| ids.contains(id));
        self.ipp_reads.retain(|id, _| ids.contains(id));
        if self.sync_capabilities() {
            self.replan();
        }
    }

    fn with_demo_state(&self, mut row: PrinterInfo) -> PrinterInfo {
        if row.route != PrinterRoute::Demo {
            return row;
        }
        row.state = if self.demo_out_of_paper {
            PrinterState::Stopped
        } else {
            PrinterState::Idle
        };
        row.problems = if self.demo_out_of_paper {
            describe(&["media-empty-error".to_string()], None, true)
        } else {
            Vec::new()
        };
        row
    }

    /// A printer with a network address as its printer last said; as it is until asked. The address that answered is
    /// the one jobs go to.
    fn with_network_state(&self, row: PrinterInfo) -> PrinterInfo {
        let (Some(endpoint), Some(read)) = (&row.ipp_endpoint, self.ipp_reads.get(&row.id)) else {
            return row;
        };
        let mut refreshed = refresh(&row, read.capabilities.as_ref());
        if read.capabilities.is_some() {
            refreshed.ipp_endpoint = Some(endpoint.preferring(&read.address));
        }
        refreshed
    }

    // MARK: Capabilities

    /// Takes the selected printer's capabilities from what is known; true when that changed them.
    pub(crate) fn sync_capabilities(&mut self) -> bool {
        let current = self
            .selected_printer()
            .and_then(|p| self.caps_by_id.get(&p.id))
            .cloned();
        if current == self.capabilities {
            return false;
        }
        self.capabilities = current;
        self.choose_sides_again();
        true
    }

    /// Reads what the printer in use can do, once; the plan follows when it arrives.
    pub(crate) fn load_capabilities(&mut self) {
        let Some(printer) = self.selected_printer().cloned() else {
            return;
        };
        if self.caps_asked.contains(&printer.id) || !self.caps_loading.insert(printer.id.clone()) {
            return;
        }
        match printer.route {
            // Read with the printer's status, and stored when it answers.
            PrinterRoute::Ipp => {
                self.caps_loading.remove(&printer.id);
            }
            PrinterRoute::Demo => {
                let caps = demo_capabilities(self.demo_duplex);
                self.capabilities_read(&printer.id, Some(caps));
            }
            PrinterRoute::System => {
                let queue = queue_of(&printer.id).unwrap_or(&printer.name).to_string();
                self.out.push(Effect::ReadCapabilities {
                    printer_id: printer.id.clone(),
                    queue,
                });
            }
        }
    }

    pub(crate) fn capabilities_read(&mut self, printer_id: &str, read: Option<Capabilities>) {
        self.caps_loading.remove(printer_id);
        // A printer that has gone from the list since it was asked is of no use.
        if !self.printers.iter().any(|p| p.id == printer_id) {
            return;
        }
        // A printer that gave no answer is asked again: it may have been asleep, or gone out of range.
        if let Some(mut read) = read {
            self.caps_asked.insert(printer_id.to_string());
            if let Some(listed) = self
                .ipp_reads
                .get(printer_id)
                .and_then(|r| r.capabilities.clone())
            {
                use_listed_papers(&mut read, &listed, self.platform);
            }
            self.caps_by_id.insert(printer_id.to_string(), read);
        }
        self.sync_capabilities();
        self.replan();
        self.finish_restore(false);
    }

    /// The demo printer's switch for two-sided; the tasks that need it see the change at once.
    pub fn set_demo_duplex(&mut self, on: bool) {
        self.revision += 1;
        self.demo_duplex = on;
        self.caps_by_id.remove(DEMO_ID);
        self.caps_asked.remove(DEMO_ID);
        self.load_capabilities();
    }

    pub fn set_demo_out_of_paper(&mut self, on: bool) {
        self.revision += 1;
        self.demo_out_of_paper = on;
        self.rebuild_printers();
    }

    pub fn demo_out_of_paper(&self) -> bool {
        self.demo_out_of_paper
    }

    /// Uses the printer for the next job; the choice is kept in the settings. A certificate of the printer that was
    /// refused is asked about now, since the user just chose it.
    pub fn select_printer(&mut self, id: &str) {
        self.revision += 1;
        if self.settings.printer_id.as_deref() == Some(id) {
            return;
        }
        // One assignment, so the choices kept for the printer replace the old ones before they are kept for it.
        let mut next = self.settings.clone();
        next.printer_id = Some(id.into());
        next.printer_name = self
            .printers
            .iter()
            .find(|p| p.id == id)
            .map(|p| p.name.clone());
        // A preset in use sets every option it holds, so what the printer remembers fills in nothing.
        let preset_in_use = self
            .applied_preset
            .as_deref()
            .and_then(|name| lazyprint_settings::find_preset(&self.user_presets, name))
            .is_some_and(|p| lazyprint_settings::preset_matches(p, &self.settings));
        if let Some(kept) = self.printer_prefs.get(id).cloned()
            && !preset_in_use
        {
            kept.apply_to(&mut next);
            if kept.sides.is_some() {
                self.sides_picked_blind = None;
            }
        }
        self.set_settings(next);
        self.status_override = None;
        self.sync_capabilities();
        self.load_capabilities();
        if let Some(chosen) = self.selected_printer().cloned()
            && chosen.ipp_endpoint.is_some()
            && chosen.route != PrinterRoute::Demo
        {
            if self.ipp_reads.contains_key(&chosen.id) {
                self.review_certificate(&chosen.id);
            } else {
                self.read_status(vec![chosen.id.clone()], Some(chosen.id), false);
            }
        }
        self.replan();
    }

    /// Keeps the paper, sides, color and quality for the printer in use, so choosing it again brings them back. The
    /// default that stands in for a chosen printer that is gone is left alone: its own were never applied.
    pub(crate) fn remember_for_printer(&mut self) {
        let Some(printer) = self.selected_printer() else {
            return;
        };
        let id = printer.id.clone();
        if self
            .settings
            .printer_id
            .as_ref()
            .is_some_and(|chosen| *chosen != id)
        {
            return;
        }
        let before = self.prefs_of(&id);
        let after = before.remembering(&self.settings);
        if after == before {
            return;
        }
        self.printer_prefs.insert(id, after);
        self.save_printer_prefs();
    }

    pub(crate) fn save_printer_prefs(&mut self) {
        let json = serde_json::to_string_pretty(&self.printer_prefs).unwrap_or_default();
        self.out.push(Effect::SavePrinterPrefs { json });
    }

    // MARK: Network printers

    /// Starts the search for network printers; the list follows it.
    pub fn start_network(&mut self) {
        self.revision += 1;
        self.out.push(Effect::StartNetwork);
    }

    pub(crate) fn network_changed(&mut self, services: Vec<Service>) {
        self.network_services = services;
        let before: HashMap<String, Vec<PrinterAddress>> = self
            .printers
            .iter()
            .filter_map(|p| {
                p.ipp_endpoint
                    .as_ref()
                    .map(|e| (p.id.clone(), e.addresses.clone()))
            })
            .collect();
        self.rebuild_printers();
        // A printer that moved is read at once, not at the next poll.
        let moved: Vec<String> = self
            .printers
            .iter()
            .filter_map(|p| {
                let old = before.get(&p.id)?;
                let endpoint = p.ipp_endpoint.as_ref()?;
                (!same_addresses(old, &endpoint.addresses)).then(|| p.id.clone())
            })
            .collect();
        for id in moved {
            self.ipp_reads.remove(&id);
        }
        self.refresh_network_status(true);
    }

    /// Asks the network printers, and the system queues that point at one, for their state, problems and supplies.
    /// `only_new` asks only the ones not asked yet.
    pub fn refresh_network_status(&mut self, only_new: bool) {
        self.revision += 1;
        if self.status_reading {
            return;
        }
        let rows: Vec<String> = self
            .printers
            .iter()
            .filter(|p| {
                p.ipp_endpoint.is_some() && (!only_new || !self.ipp_reads.contains_key(&p.id))
            })
            .map(|p| p.id.clone())
            .collect();
        if rows.is_empty() {
            return;
        }
        self.status_reading = true;
        self.read_status(rows, None, true);
    }

    fn read_status(&mut self, ids: Vec<String>, review: Option<String>, status: bool) {
        let mut pending = HashMap::new();
        for id in ids {
            if let Some(endpoint) = self
                .printers
                .iter()
                .find(|p| p.id == id)
                .and_then(|p| p.ipp_endpoint.clone())
            {
                let request = self.new_id();
                self.out.push(Effect::ReadNetwork {
                    request,
                    printer_id: id.clone(),
                    endpoint: endpoint.clone(),
                });
                pending.insert(id, (request, endpoint));
            }
        }
        if pending.is_empty() {
            if status {
                self.status_reading = false;
            }
            return;
        }
        self.reads.push(ReadBatch {
            pending,
            answers: Vec::new(),
            review,
            status,
        });
    }

    /// What a network printer answered; none when the read could not be done, which counts as no answer from it.
    /// An answer to a request that is not waiting any more is dropped.
    pub(crate) fn network_read(
        &mut self,
        request: u64,
        printer_id: &str,
        check: Option<AddressCheck>,
    ) {
        let Some(at) = self.reads.iter().position(|b| {
            b.pending
                .get(printer_id)
                .is_some_and(|(r, _)| *r == request)
        }) else {
            return;
        };
        let batch = &mut self.reads[at];
        let (_, endpoint) = batch
            .pending
            .remove(printer_id)
            .expect("pending was checked");
        let check = check.unwrap_or_else(|| AddressCheck {
            address: endpoint.addresses[0].clone(),
            capabilities: None,
            certificate: None,
            error: Some("it did not answer in time".into()),
        });
        batch
            .answers
            .push((printer_id.to_string(), endpoint, check));
        if !batch.pending.is_empty() {
            return;
        }
        let batch = self.reads.remove(at);
        self.finish_read(batch);
    }

    fn finish_read(&mut self, batch: ReadBatch) {
        let mut dropped = false;
        for (id, endpoint, check) in batch.answers {
            let now = self
                .printers
                .iter()
                .find(|p| p.id == id)
                .and_then(|p| p.ipp_endpoint.as_ref());
            // An answer for addresses the printer no longer has is dropped, and that printer is read again.
            if !now.is_some_and(|n| same_addresses(&n.addresses, &endpoint.addresses)) {
                dropped = true;
                continue;
            }
            self.ipp_reads.insert(id.clone(), check.clone());
            let Some(caps) = check.capabilities else {
                continue;
            };
            let Some(route) = self.printers.iter().find(|p| p.id == id).map(|p| p.route) else {
                continue;
            };
            // A network printer is printed to as it says; a queue's own capabilities win, IPP's stand in until they come.
            if route == PrinterRoute::Ipp {
                self.caps_by_id.insert(id.clone(), caps);
                self.caps_asked.insert(id);
            } else if let Some(own) = self.caps_by_id.get_mut(&id) {
                use_listed_papers(own, &caps, self.platform);
            } else {
                self.caps_by_id.insert(id, caps);
            }
        }
        self.rebuild_printers();
        self.sync_capabilities();
        self.replan();
        self.finish_restore(false);
        if batch.status {
            self.status_reading = false;
            if dropped {
                let unread: Vec<String> = self
                    .printers
                    .iter()
                    .filter(|p| p.ipp_endpoint.is_some() && !self.ipp_reads.contains_key(&p.id))
                    .map(|p| p.id.clone())
                    .collect();
                if !unread.is_empty() {
                    self.status_reading = true;
                    self.read_status(unread, None, true);
                }
            }
        }
        if let Some(id) = batch.review {
            self.review_certificate(&id);
        }
    }

    // MARK: Certificates

    /// A refused certificate of the printer is shown to the user, who may trust it; the printer is then asked again.
    /// Only a printer the user just chose or printed to comes here, never a background read.
    fn review_certificate(&mut self, printer_id: &str) {
        // A job waiting on its own question keeps it; a review of another printer would take its place.
        if self
            .run
            .as_ref()
            .is_some_and(|r| r.awaiting_certificate.is_some())
        {
            return;
        }
        let Some(certificate) = self
            .ipp_reads
            .get(printer_id)
            .and_then(|r| r.certificate.clone())
            .filter(|c| c.can_trust())
        else {
            return;
        };
        let Some(printer) = self.printers.iter().find(|p| p.id == printer_id).cloned() else {
            return;
        };
        self.certificate_request = Some(CertificateRequest {
            device_uuid: certificate.device_uuid.clone().or_else(|| {
                printer
                    .ipp_endpoint
                    .as_ref()
                    .and_then(|e| e.uuid().map(String::from))
            }),
            name: printer.name.clone(),
            certificate,
        });
        self.certificate_printer = Some(printer);
    }

    /// The user trusts the certificate the alert asks about: it is pinned, and the job that waited goes on or the
    /// printer is asked again.
    pub fn trust_certificate(&mut self) {
        self.revision += 1;
        let Some(request) = self.certificate_request.take() else {
            return;
        };
        self.out.push(Effect::TrustCertificate {
            certificate: request.certificate,
            device_uuid: request.device_uuid,
            name: request.name,
        });
        if self.certificate_wait_ends(true) {
            self.certificate_printer = None;
            return;
        }
        if let Some(printer) = self.certificate_printer.take() {
            self.read_status(vec![printer.id], None, false);
        }
    }

    /// The user does not trust it.
    pub fn decline_certificate(&mut self) {
        self.revision += 1;
        self.certificate_request = None;
        self.certificate_printer = None;
        self.certificate_wait_ends(false);
    }

    /// Lists a printer added by address, and uses it for the next job.
    pub fn select_added(&mut self, address: &PrinterAddress) {
        self.revision += 1;
        let found = self
            .printers
            .iter()
            .find(|p| {
                p.ipp_endpoint
                    .as_ref()
                    .is_some_and(|e| e.addresses.contains(address))
            })
            .map(|p| p.id.clone());
        if let Some(id) = found {
            self.select_printer(&id);
        }
    }
}
