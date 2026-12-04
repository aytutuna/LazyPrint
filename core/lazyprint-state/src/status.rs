//! The status line's short text: at most six words, facts only. The whole sentence stays the accessible label.

const MAX_WORDS: usize = 6;

fn words(text: &str) -> usize {
    text.split_whitespace()
        .filter(|t| t.chars().any(char::is_alphanumeric))
        .count()
}

fn first_sentence(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i + 2 < chars.len() {
        let next = chars[i + 2];
        if ".!?".contains(chars[i])
            && chars[i + 1] == ' '
            && (next.is_uppercase() || next.is_ascii_digit())
        {
            return chars[..i].iter().collect();
        }
        i += 1;
    }
    if text.ends_with('.') && !text.ends_with('\u{2026}') {
        return text[..text.len() - 1].to_string();
    }
    text.to_string()
}

/// "Sent 3 sheets" from "Sent 3 sheets \u{00D7} 2 to HP".
fn sent_head(text: &str) -> Option<String> {
    let rest = text.strip_prefix("Sent ")?;
    let (count, rest) = rest.split_once(' ')?;
    count.parse::<u32>().ok()?;
    let word = rest.split(|c: char| !c.is_alphabetic()).next()?;
    matches!(word, "sheet" | "sheets").then(|| format!("Sent {count} {word}"))
}

fn head_of(text: &str, printer_name: Option<&str>) -> String {
    if text.starts_with("Ready for \u{201C}") {
        return match printer_name {
            Some(name) if !name.is_empty() => format!("Ready \u{2014} {name}"),
            _ => "Ready".into(),
        };
    }
    if let Some(sent) = sent_head(text) {
        return sent;
    }
    let first = first_sentence(text);
    if words(&first) <= MAX_WORDS {
        return first;
    }
    for mark in [" \u{2014} ", ": ", ", "] {
        if let Some(at) = first.find(mark).filter(|at| *at > 0) {
            let before = &first[..at];
            if words(before) <= MAX_WORDS {
                return before.to_string();
            }
        }
    }
    let facts: Vec<&str> = first.split(" \u{00B7} ").collect();
    if facts.len() > 1 && words(facts[0]) <= MAX_WORDS {
        let mut shown = facts[0].to_string();
        for fact in &facts[1..] {
            let next = format!("{shown} \u{00B7} {fact}");
            if words(&next) > MAX_WORDS {
                break;
            }
            shown = next;
        }
        return shown;
    }
    let mut kept: Vec<&str> = Vec::new();
    let mut count = 0;
    for token in first.split(' ').filter(|t| !t.is_empty()) {
        if token.chars().any(char::is_alphanumeric) {
            count += 1;
            if count > MAX_WORDS {
                break;
            }
        }
        kept.push(token);
    }
    let joined = kept.join(" ");
    format!(
        "{}\u{2026}",
        joined.trim_end_matches([',', ':', ';', '.', ' '])
    )
}

pub(crate) fn short(message: &str, printer_name: Option<&str>) -> String {
    let text = message.trim();
    if text.is_empty() {
        return String::new();
    }
    head_of(text, printer_name)
}
