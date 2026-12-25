//! What the stored reviews say about the heads of the listed pull requests.
use crate::{
    oversight::checks::ready,
    review::{gate, part_report},
};
use pg_worker_core::{review_split::SeatVerdict, review_text};
use serde::de::{Deserializer as _, MapAccess, Visitor};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(super) struct Reviews {
    /// Heads accepted on exactly that commit.
    pub accepted: BTreeSet<String>,
    /// Heads a stored approval of an ancestor still covers.
    pub covered: BTreeSet<String>,
    /// Heads a review asked to change, with the number of open HIGH and MED when it is known.
    pub changes: BTreeMap<String, Option<usize>>,
    /// Heads in the `head_sha` of a run record that cannot be used.
    pub unreadable: BTreeSet<String>,
    /// Run records that cannot be used, whoever they belong to.
    pub skipped: BTreeSet<PathBuf>,
}

impl Reviews {
    /// Count a receipt that cannot be used. A run record concerns only the head in its
    /// `head_sha`; a train receipt is the file of the one head `train_head`.
    fn skip(&mut self, path: &Path, train_head: Option<&str>, heads: &BTreeSet<&str>) {
        self.skipped.insert(path.to_owned());
        let head = if path.ends_with("record.json") {
            head_sha(&fs::read(path).unwrap_or_default())
        } else {
            train_head.map(str::to_owned)
        };
        self.unreadable
            .extend(head.filter(|head| heads.contains(head.as_str())));
    }
}

/// The top-level `head_sha` of a record, also of one that is damaged after it.
pub(crate) fn head_sha(bytes: &[u8]) -> Option<String> {
    struct Record<'a>(&'a mut Option<String>);
    impl<'de> Visitor<'de> for Record<'_> {
        type Value = ();
        fn expecting(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            out.write_str("a run record")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
            while let Some(key) = map.next_key::<String>()? {
                let value = map.next_value::<Value>()?;
                if key == "head_sha" {
                    *self.0 = value.as_str().map(str::to_owned);
                }
            }
            Ok(())
        }
    }
    let mut head = None;
    // The error of a damaged record comes after the fields that are whole.
    let _ = serde_json::Deserializer::from_slice(bytes).deserialize_map(Record(&mut head));
    head
}

/// Where the stored reviews live and which accept gate counts them.
pub(super) struct Store<'a> {
    pub home: &'a Path,
    pub repo: &'a Path,
    pub env: &'a BTreeMap<String, String>,
}

impl Store<'_> {
    /// Everything the stored reviews say about these pull requests.
    pub(super) fn read(&self, slug: &str, pulls: &[Value]) -> Result<Reviews, String> {
        let accept_dir = self.env.get("PG_LAND_ACCEPT_DIR").map(Path::new);
        let single = self.env.get("PG_LAND_SINGLE_SEAT").map(String::as_str);
        let heads: BTreeSet<&str> = pulls
            .iter()
            .filter_map(|pull| pull["head"]["sha"].as_str())
            .collect();
        let mut reviews = Reviews::default();
        let accepted = ready::accepted_heads(
            self.home,
            slug,
            pulls,
            accept_dir,
            single,
            &mut |path, head, _| {
                reviews.skip(path, head, &heads);
                Ok(())
            },
        )?;
        reviews.accepted = accepted;
        for pull in pulls {
            let Some(head) = pull["head"]["sha"].as_str() else {
                continue;
            };
            let base = pull["base"]["sha"].as_str().unwrap_or_default();
            match gate::approved(self.repo, head, base) {
                Some(reviewed) if reviewed == head => reviews.accepted.insert(reviewed),
                Some(_) => reviews.covered.insert(head.to_owned()),
                None => false,
            };
        }
        self.changes(&heads, &mut reviews)?;
        Ok(reviews)
    }

    /// REQUEST_CHANGES answers of review seats, and the rounds a native writer recorded.
    fn changes(&self, heads: &BTreeSet<&str>, reviews: &mut Reviews) -> Result<(), String> {
        let root = self.home.join(".local/state/plangraph/runs");
        let runs = fs::read_dir(root).map_err(|_| "run records unavailable")?;
        let mut findings = BTreeMap::<String, BTreeSet<String>>::new();
        for run in runs.flatten() {
            if run.file_type().is_ok_and(|kind| kind.is_file()) {
                continue;
            }
            let path = run.path().join("record.json");
            let record = match fs::read(&path) {
                Ok(bytes) => serde_json::from_slice::<Value>(&bytes)
                    .ok()
                    .filter(Value::is_object),
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(_) => None,
            };
            let Some(record) = record else {
                reviews.skip(&path, None, heads);
                continue;
            };
            for round in record["reviews"].as_array().into_iter().flatten() {
                let head = round["head"].as_str().unwrap_or_default();
                if round["verdict"] == "REQUEST_CHANGES" && heads.contains(head) {
                    reviews.changes.entry(head.to_owned()).or_default();
                }
            }
            let head = record["head_sha"].as_str().unwrap_or_default();
            if record["role"] != "review" || !heads.contains(head) {
                continue;
            }
            let answer = review_text::record_answer(&record).unwrap_or_default();
            let verdict =
                review_text::completed_seat_verdict(&record, &answer).map(|d| d.verdict());
            if verdict != Some(SeatVerdict::RequestChanges) {
                continue;
            }
            reviews.changes.entry(head.to_owned()).or_default();
            findings.entry(head.to_owned()).or_default().extend(
                part_report::findings(&record)
                    .into_iter()
                    .filter(|(level, _)| level != "LOW")
                    .map(|(_, line)| line),
            );
        }
        for (head, lines) in findings {
            if !lines.is_empty() {
                reviews.changes.insert(head, Some(lines.len()));
            }
        }
        Ok(())
    }
}
