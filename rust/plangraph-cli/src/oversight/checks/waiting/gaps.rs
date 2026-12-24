//! What a waiting pass could not check: the line of its finding and the run's log record.
use serde_json::{json, Map, Value};

#[derive(Default)]
pub(super) struct Gaps {
    /// Reads that failed, and why.
    pub reads: Vec<(&'static str, String)>,
    /// Items that could not be confirmed, and why each.
    pub items: Vec<(String, String)>,
    /// Lanes that could not be counted, and why.
    pub lanes: Vec<(String, String)>,
}

fn counted(count: usize, what: &str) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {what}{plural}")
}

impl Gaps {
    /// Counts and the fixed names of the failed reads only: the runner cuts the line at 150
    /// characters and redacts long words, so it carries no key, lane name or reason.
    pub fn line(&self) -> Option<String> {
        let mut parts = Vec::new();
        if !self.items.is_empty() {
            let count = counted(self.items.len(), "item");
            parts.push(format!("{count} not checked"));
        }
        if !self.reads.is_empty() {
            let names: Vec<_> = self.reads.iter().map(|(name, _)| *name).collect();
            parts.push(format!("not read: {}", names.join(", ")));
        }
        if !self.lanes.is_empty() {
            let count = counted(self.lanes.len(), "lane");
            parts.push(format!("{count} skipped"));
        }
        (!parts.is_empty()).then(|| parts.join("; "))
    }

    /// Every key, lane and read with its own reason, for the run's log record.
    pub fn log(&self) -> Option<Value> {
        let why = |reason: &str| pg_worker_core::redact::redact(reason);
        let named = |rows: &[(String, String)]| -> Vec<String> {
            let rows = rows.iter();
            rows.map(|(name, reason)| format!("{name} ({})", why(reason)))
                .collect()
        };
        let reads = self.reads.iter();
        let lists = [
            (
                "reads",
                reads
                    .map(|(name, reason)| format!("{name}: {}", why(reason)))
                    .collect(),
            ),
            ("items", named(&self.items)),
            ("lanes", named(&self.lanes)),
        ];
        let log: Map<String, Value> = lists
            .into_iter()
            .filter(|(_, rows): &(_, Vec<String>)| !rows.is_empty())
            .map(|(key, rows)| (key.to_owned(), json!(rows)))
            .collect();
        (!log.is_empty()).then_some(Value::Object(log))
    }
}
