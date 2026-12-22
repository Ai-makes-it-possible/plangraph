//! What a waiting pass could not check: the line of its finding and the run's log record.
use serde_json::{json, Map, Value};

/// The runner cuts the reason of a finding here.
const LINE_CHARS: usize = 150;

#[derive(Default)]
pub(super) struct Gaps {
    /// Reads that failed, and why.
    pub reads: Vec<(&'static str, String)>,
    /// Items that could not be confirmed, and why the first of them.
    pub items: Vec<String>,
    pub why: String,
    /// Lanes that could not be counted, and why.
    pub lanes: Vec<(String, String)>,
}

/// One counted group of the shortened line.
struct Group {
    head: String,
    names: Vec<String>,
    shown: usize,
}

impl Group {
    /// Count the names; `shown` of them are written out from the start.
    fn new(what: &str, state: &str, names: Vec<String>, shown: usize) -> Self {
        Self {
            head: format!("{} {state}", counted(names.len(), what)),
            shown: shown.min(names.len()),
            names,
        }
    }

    fn text(&self) -> String {
        if self.shown == 0 {
            return self.head.clone();
        }
        let shown = self.names[..self.shown].join(", ");
        match self.names.len() - self.shown {
            0 => format!("{}: {shown}", self.head),
            rest => format!("{}: {shown} +{rest}", self.head),
        }
    }
}

fn counted(count: usize, what: &str) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {what}{plural}")
}

fn render(groups: &[Group]) -> String {
    let filled = groups.iter().filter(|group| !group.names.is_empty());
    filled.map(Group::text).collect::<Vec<_>>().join("; ")
}

impl Gaps {
    /// Every part in full when that fits; else every count, then whole names while there is room
    /// and the rest as "+N". The items come first, with at least their first name.
    pub fn line(&self) -> Option<String> {
        let mut parts = Vec::new();
        if !self.items.is_empty() {
            let count = counted(self.items.len(), "item");
            let names = self.items.join(", ");
            parts.push(format!("{count} not checked ({}): {names}", self.why));
        }
        let reads = self.reads.iter();
        parts.extend(reads.map(|(name, why)| format!("{name}: {why}")));
        if !self.lanes.is_empty() {
            let count = counted(self.lanes.len(), "lane");
            let names = self.lane_names().join(", ");
            parts.push(format!("{count} not checked: {names}"));
        }
        if parts.is_empty() {
            return None;
        }
        let full = parts.join("; ");
        Some(if full.chars().count() <= LINE_CHARS {
            full
        } else {
            self.short()
        })
    }

    fn short(&self) -> String {
        let reads = self.reads.iter().map(|(name, _)| (*name).to_owned());
        let mut groups = [
            Group::new("item", "not checked", self.items.clone(), 1),
            Group::new("read", "failed", reads.collect(), 0),
            Group::new("lane", "not checked", self.lane_names(), 0),
        ];
        // The failed reads explain the rest, so their names take room first.
        for index in [1, 2, 0] {
            while groups[index].shown < groups[index].names.len() {
                groups[index].shown += 1;
                if render(&groups).chars().count() > LINE_CHARS {
                    groups[index].shown -= 1;
                    break;
                }
            }
        }
        render(&groups)
    }

    fn lane_names(&self) -> Vec<String> {
        self.lanes.iter().map(|(name, _)| name.clone()).collect()
    }

    /// Every name and reason, for the run's log record.
    pub fn log(&self) -> Option<Value> {
        let reads = self.reads.iter();
        let lanes = self.lanes.iter();
        let lists = [
            (
                "reads",
                reads.map(|(name, why)| format!("{name}: {why}")).collect(),
            ),
            ("items", self.items.clone()),
            (
                "lanes",
                lanes.map(|(name, why)| format!("{name} ({why})")).collect(),
            ),
        ];
        let mut log: Map<String, Value> = lists
            .into_iter()
            .filter(|(_, rows): &(_, Vec<String>)| !rows.is_empty())
            .map(|(key, rows)| (key.to_owned(), json!(rows)))
            .collect();
        if !self.items.is_empty() {
            log.insert("why".into(), json!(self.why));
        }
        (!log.is_empty()).then_some(Value::Object(log))
    }
}
