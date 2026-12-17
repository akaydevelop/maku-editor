//! Project Manager form values and size readouts.

use craft::ui::patterns::form_dialogs::DialogFields;
use serde_json::{Value, json};

pub fn mb(b: u64) -> String {
    if b >= 1 << 30 { format!("{:.2} GB", b as f64 / (1u64 << 30) as f64) } else { format!("{:.1} MB", b as f64 / (1u64 << 20) as f64) }
}

pub fn pm_params(fields: &DialogFields, sequences: &[u64], dry: bool) -> Value {
    let selected: Vec<u64> = sequences.iter().copied().filter(|id| fields.bool(&format!("seq.{id}")).unwrap_or(false)).collect();
    json!({
        "destination": fields.text("destination").unwrap_or_default(),
        "mode": fields.text("mode").unwrap_or("collect"),
        "sequences": selected,
        "excludeUnused": fields.bool("excludeUnused").unwrap_or(true),
        "handles": fields.int("handles").unwrap_or(30),
        "preset": fields.text("preset").unwrap_or("prores_lt"),
        "includeProxies": fields.bool("includeProxies").unwrap_or(true),
        "includePreviews": fields.bool("includePreviews").unwrap_or(false),
        "dryRun": dry,
    })
}
