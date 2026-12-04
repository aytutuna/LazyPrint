//! The two-sided job waiting for its backs, kept on disk so the iPhone can pick it up after the app was ended.

use lazyprint_layout::PageSelection;
use lazyprint_settings::PrintSettings;
use serde_json::{Value, json};

#[derive(Clone, Debug, PartialEq)]
pub struct PendingBacks {
    pub printer_id: String,
    pub settings: PrintSettings,
    pub range: Option<Vec<usize>>,
    pub page_selection: PageSelection,
    pub reverse_order: bool,
    pub paths: Vec<String>,
    /// The quarter turns of each file's pages, in the order of `paths`.
    pub turns: Vec<Vec<u8>>,
}

impl PendingBacks {
    pub fn to_json(&self) -> String {
        json!({
            "printerId": self.printer_id,
            "settings": serde_json::to_value(&self.settings).unwrap_or(Value::Null),
            "range": self.range,
            "pageSelection": serde_json::to_value(self.page_selection).unwrap_or(Value::Null),
            "reverseOrder": self.reverse_order,
            "paths": self.paths,
            "turns": self.turns,
        })
        .to_string()
    }

    pub fn from_json(text: &str) -> Option<Self> {
        let value: Value = serde_json::from_str(text).ok()?;
        let object = value.as_object()?;
        Some(Self {
            printer_id: object.get("printerId")?.as_str()?.to_string(),
            settings: PrintSettings::from_value(object.get("settings")?).ok()?,
            range: object
                .get("range")
                .and_then(|r| serde_json::from_value(r.clone()).ok()),
            page_selection: object
                .get("pageSelection")
                .and_then(|r| serde_json::from_value(r.clone()).ok())
                .unwrap_or_default(),
            reverse_order: object
                .get("reverseOrder")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            paths: serde_json::from_value(object.get("paths")?.clone()).ok()?,
            turns: object
                .get("turns")
                .and_then(|t| serde_json::from_value(t.clone()).ok())
                .unwrap_or_default(),
        })
    }
}
