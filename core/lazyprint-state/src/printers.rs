//! The printer list: system queues and network printers merged into one row per physical printer.

use crate::types::*;
use lazy_ipp::capabilities::{Capabilities, PrinterState as IppState};
use lazy_ipp::endpoint::{Endpoint, choose};
use lazy_ipp::problems::describe;
use lazy_ipp::txt::uuid_key;

/// What a queue's port says about the printer behind it: host names and addresses in lower case.
struct Hints {
    hosts: Vec<String>,
}

fn is_virtual(queue: &SystemQueue) -> bool {
    let name = queue.name.to_lowercase();
    let port = queue.port.as_deref().unwrap_or("").to_uppercase();
    let words: Vec<&str> = name
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    queue.is_virtual
        || name.contains("print to pdf")
        || name.contains("send to")
        || words.iter().any(|w| *w == "xps" || *w == "onenote")
        || name.trim() == "fax"
        || name.contains("(fax)")
        || port.starts_with("PORTPROMPT:")
        || port.starts_with("SHRFAX:")
}

fn host_key(host: &str) -> String {
    let mut text = host
        .trim()
        .trim_matches(|c| c == '[' || c == ']')
        .trim_end_matches('.')
        .to_lowercase();
    if let Some(zone) = text.find('%') {
        text.truncate(zone);
    }
    text
}

fn ipv4_in(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let bytes: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit()
            && (i == 0 || !(bytes[i - 1].is_ascii_digit() || bytes[i - 1] == '.'))
        {
            let mut j = i;
            while j < bytes.len() && (bytes[j].is_ascii_digit() || bytes[j] == '.') {
                j += 1;
            }
            let candidate: String = bytes[i..j].iter().collect();
            let parts: Vec<&str> = candidate.split('.').collect();
            if parts.len() == 4 && parts.iter().all(|p| !p.is_empty() && p.len() <= 3) {
                found.push(candidate);
            }
            i = j;
        } else {
            i += 1;
        }
    }
    found
}

fn hints_of(queue: &SystemQueue) -> Hints {
    let port = queue.port.as_deref().unwrap_or("").trim();
    let mut hosts = Vec::new();
    if let Some(at) = port.find("://").filter(|at| *at > 0) {
        let mut authority = &port[at + 3..];
        if let Some(end) = authority.find(['/', '?', '#']) {
            authority = &authority[..end];
        }
        if let Some(at) = authority.rfind('@') {
            authority = &authority[at + 1..];
        }
        let host = if let Some(rest) = authority.strip_prefix('[') {
            rest.split(']').next().unwrap_or("")
        } else {
            authority.split(':').next().unwrap_or("")
        };
        // A DNS-SD URI names a service, not a host.
        if !host.is_empty() && !host.to_lowercase().contains("._tcp") {
            hosts.push(host_key(host));
        }
    } else {
        let text = if port.to_lowercase().starts_with("ip_") {
            &port[3..]
        } else {
            port
        };
        hosts.extend(ipv4_in(text));
    }
    Hints { hosts }
}

fn name_key(name: &str) -> Option<String> {
    let lowered = name.to_lowercase();
    let mut words: Vec<String> = Vec::new();
    let mut word = String::new();
    for c in lowered.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            word.push(c);
        } else if !word.is_empty() {
            words.push(std::mem::take(&mut word));
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    (!words.is_empty()).then(|| words.join(" "))
}

fn by_uuid<'a>(queue: &SystemQueue, left: &'a [Endpoint]) -> Option<&'a Endpoint> {
    let key = uuid_key(queue.uuid.as_deref())?;
    left.iter()
        .find(|e| uuid_key(e.uuid()).as_deref() == Some(&key))
}

fn by_host<'a>(hints: &Hints, left: &'a [Endpoint]) -> Option<&'a Endpoint> {
    left.iter().find(|e| {
        e.addresses
            .iter()
            .any(|a| hints.hosts.contains(&host_key(&a.host)))
    })
}

fn by_name<'a>(queue: &SystemQueue, hints: &Hints, left: &'a [Endpoint]) -> Option<&'a Endpoint> {
    if !hints.hosts.is_empty() {
        return None;
    }
    let own = uuid_key(queue.uuid.as_deref());
    let names: Vec<String> = [Some(queue.name.as_str()), queue.model.as_deref()]
        .into_iter()
        .flatten()
        .filter_map(name_key)
        .collect();
    let mut found = left.iter().filter(|e| {
        if let (Some(own), Some(other)) = (&own, uuid_key(e.uuid()))
            && *own != other
        {
            return false;
        }
        name_key(&e.name).is_some_and(|k| names.contains(&k))
            || e.instance_names
                .iter()
                .any(|n| name_key(n).is_some_and(|k| names.contains(&k)))
    });
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

fn queue_row(queue: &SystemQueue, hints: &Hints, endpoint: Option<&Endpoint>) -> PrinterInfo {
    let problems = queue_problems(&queue.states);
    let state = if queue.states.contains(&QueueState::Offline) {
        PrinterState::Offline
    } else if problems.iter().any(|p| p.is_error) {
        PrinterState::Stopped
    } else if queue.states.contains(&QueueState::Busy) {
        PrinterState::Printing
    } else {
        PrinterState::Idle
    };
    let model = endpoint.and_then(|e| e.txt.model.clone()).or_else(|| {
        queue
            .model
            .as_ref()
            .map(|m| m.trim().to_string())
            .filter(|m| !m.is_empty())
    });
    PrinterInfo {
        id: format!("system:{}", queue.name),
        name: queue.name.clone(),
        model,
        address: endpoint
            .and_then(|e| e.addresses.first().map(|a| a.host.clone()))
            .or_else(|| hints.hosts.first().cloned()),
        route: PrinterRoute::System,
        ipp_endpoint: endpoint.cloned(),
        is_default: queue.is_default,
        state,
        problems: problems.clone(),
        supplies: Vec::new(),
        queue: Some(QueueStatus { state, problems }),
    }
}

fn endpoint_row(endpoint: &Endpoint) -> PrinterInfo {
    let id = match uuid_key(endpoint.uuid()) {
        Some(_) => {
            let text = endpoint.uuid().unwrap_or("").trim().to_lowercase();
            text.strip_prefix("urn:uuid:").unwrap_or(&text).to_string()
        }
        None => endpoint.key.clone(),
    };
    PrinterInfo {
        id: format!("ipp:{id}"),
        name: endpoint.name.clone(),
        model: endpoint.txt.model.clone(),
        address: endpoint.addresses.first().map(|a| a.host.clone()),
        route: PrinterRoute::Ipp,
        ipp_endpoint: Some(endpoint.clone()),
        is_default: false,
        state: PrinterState::Unknown,
        problems: Vec::new(),
        supplies: Vec::new(),
        queue: None,
    }
}

/// One row per physical printer, whichever ways it is listed. A system queue and the IPP printer it points at are one
/// row, found by UUID, else by a host or address in the queue's port, else by name; it is routed through the queue and
/// keeps the IPP endpoint for status. Each way is tried for all queues before the next, so a weak match never takes a
/// printer from a queue that points at it. System queues come first, then the network printers no queue matched, then
/// the demo printer.
pub(crate) fn merge(
    queues: &[SystemQueue],
    services: &[lazy_ipp::endpoint::Service],
) -> Vec<PrinterInfo> {
    let mut left = choose(services);
    let real: Vec<(&SystemQueue, Hints)> = queues
        .iter()
        .filter(|q| !is_virtual(q))
        .map(|q| (q, hints_of(q)))
        .collect();
    let mut twins: Vec<Option<Endpoint>> = vec![None; real.len()];
    for way in 0..3 {
        for (i, (queue, hints)) in real.iter().enumerate() {
            if twins[i].is_some() {
                continue;
            }
            let found = match way {
                0 => by_uuid(queue, &left),
                1 => by_host(hints, &left),
                _ => by_name(queue, hints, &left),
            };
            if let Some(found) = found.cloned() {
                left.retain(|e| e.key != found.key);
                twins[i] = Some(found);
            }
        }
    }
    let mut rows: Vec<PrinterInfo> = real
        .iter()
        .zip(&twins)
        .map(|((q, h), t)| queue_row(q, h, t.as_ref()))
        .collect();
    rows.extend(left.iter().map(endpoint_row));
    rows.push(PrinterInfo {
        id: DEMO_ID.into(),
        name: DEMO_NAME.into(),
        model: None,
        address: None,
        route: PrinterRoute::Demo,
        ipp_endpoint: None,
        is_default: false,
        state: PrinterState::Idle,
        problems: Vec::new(),
        supplies: Vec::new(),
        queue: None,
    });
    rows
}

/// The printer's state, problems and supplies from what it just said; none is a printer that did not answer. A
/// printer with a queue keeps the queue's problems beside IPP's, and its offline or stopped state wins; one that does
/// not answer IPP is as the queue says, since it may print through its port all the same.
pub(crate) fn refresh(printer: &PrinterInfo, capabilities: Option<&Capabilities>) -> PrinterInfo {
    let mut row = printer.clone();
    let queue = if printer.route == PrinterRoute::System {
        printer.queue.as_ref()
    } else {
        None
    };
    let Some(caps) = capabilities else {
        if let Some(queue) = queue {
            row.state = queue.state;
            row.problems = queue.problems.clone();
        } else {
            row.state = PrinterState::Offline;
            row.problems = describe(&[], None, false);
        }
        row.supplies = Vec::new();
        return row;
    };
    row.state = match caps.state {
        IppState::Processing => PrinterState::Printing,
        IppState::Stopped => PrinterState::Stopped,
        IppState::Idle => PrinterState::Idle,
    };
    row.problems = describe(&caps.state_reasons, Some(&caps.state_message), true);
    if let Some(queue) = queue {
        if matches!(queue.state, PrinterState::Offline | PrinterState::Stopped) {
            row.state = queue.state;
        }
        let mut problems = queue.problems.clone();
        problems.extend(
            row.problems
                .iter()
                .filter(|p| !queue.problems.iter().any(|q| q.title == p.title))
                .cloned(),
        );
        row.problems = problems;
    }
    row.supplies = caps
        .supplies
        .iter()
        .filter(|s| !s.supply_type.to_lowercase().starts_with("waste"))
        .map(|s| Supply {
            name: s.name.clone(),
            color: (!s.color.is_empty()).then(|| s.color.clone()),
            level: (0..=100).contains(&s.level).then_some(s.level),
            is_low: s.level >= 0 && s.low_level.is_some_and(|low| s.level <= low),
        })
        .collect();
    row
}
