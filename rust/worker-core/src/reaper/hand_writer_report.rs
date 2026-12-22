//! The private full report and bounded journal projection of a hand-writer pass.
use crate::{disk_hygiene::Report, run::record_io};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    cmp::Reverse,
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
};

/// Structured automatic cleanup details alongside the existing disk report.
#[derive(Debug, Default, Serialize)]
pub struct AutomaticDetails {
    pub(super) kept_counts: BTreeMap<&'static str, usize>,
    pub(super) removed: Vec<Removal>,
    pub(super) nested: Vec<String>,
    file: Option<PathBuf>,
}

#[derive(Debug, Serialize)]
pub(super) struct Removal {
    pub(super) path: String,
    pub(super) bytes: u64,
}

impl AutomaticDetails {
    /// Record a skipped lock acquisition in the bounded summary.
    pub(super) fn busy() -> Self {
        Self {
            kept_counts: BTreeMap::from([("cleanup_busy", 1)]),
            ..Self::default()
        }
    }

    /// Keep one private, atomic full report under the shared cleanup lock.
    pub(crate) fn persist(report: &mut Report, state: &Path, name: &str) -> io::Result<()> {
        let file = state.join(name);
        let data = json!({
            "report": report,
            "details": report.automatic,
        });
        record_io::atomic_write_private_in_existing_dir(&file, &serde_json::to_vec(&data)?)?;
        report.automatic.file = Some(file);
        Ok(())
    }
}

/// Bound text before JSON escaping, including worst-case expansion of control characters.
fn excerpt(text: &str) -> String {
    let mut chars = text.chars();
    let mut sample: String = chars.by_ref().take(200).collect();
    if chars.next().is_some() {
        sample.push('…');
    }
    sample
}

/// Summarize reason totals and the largest proposed or applied removals for journald.
pub fn hand_writer_summary(report: &Report) -> Value {
    let mut removals: Vec<_> = report.automatic.removed.iter().collect();
    removals.sort_unstable_by_key(|removal| (Reverse(removal.bytes), &removal.path));
    let top: Vec<_> = removals
        .iter()
        .take(10)
        .map(|row| json!({"path": excerpt(&row.path), "bytes": row.bytes}))
        .collect();
    let (would_remove, removed): (Vec<_>, Vec<_>) = report
        .actions
        .iter()
        .take(10)
        .map(|line| excerpt(line))
        .partition(|line| line.starts_with("would remove "));
    let kept: Vec<_> = report.skipped.iter().take(10).map(|s| excerpt(s)).collect();
    json!({
        "report_only": report.dry_run,
        "removed": removed,
        "would_remove": would_remove,
        "removal_count": removals.len(),
        "kept": kept,
        "kept_counts": report.automatic.kept_counts,
        "nested_count": report.automatic.nested.len(),
        "top_by_size": top,
        "freed_bytes": report.freed_bytes,
        "estimated_bytes": removals.iter().fold(0u64, |total, row| total.saturating_add(row.bytes)),
        "report_file": report.automatic.file.as_ref().map(|file| excerpt(&file.to_string_lossy())),
        "error": report.error.as_deref().map(excerpt),
    })
}

/// Group keep decisions by a finite set of reasons independent of paths or command output.
pub(super) fn keep_reason(error: &io::Error) -> &'static str {
    if let Some(authority) = error
        .get_ref()
        .and_then(|cause| cause.downcast_ref::<super::Unavailable>())
    {
        return authority.context;
    }
    if error
        .get_ref()
        .is_some_and(|cause| cause.is::<super::hand_writer::StatusUnreadable>())
    {
        return "status_unreadable";
    }
    let message = error.to_string();
    match message.split(':').next().unwrap_or_default() {
        "protected project" => "protected_project",
        "open PR" => "open_pr",
        "no merged or closed PR" => "no_finished_pr",
        "no checked-out branch" | "unborn HEAD" => "no_branch",
        "no origin remote" | "origin has no hosted pull requests" => "no_hosted_origin",
        "dirty checkout" => "dirty_checkout",
        "status_unreadable" => "status_unreadable",
        "local stash" => "local_stash",
        "no advertised origin refs" | "unpushed commits" => "unpublished",
        "in use by a live process" => "live_process",
        "pinned or referenced by a run or user unit" => "pinned_run_or_unit",
        "Cargo target is leased" => "leased_cache",
        "clone owns or uses another checkout" => "linked_checkout",
        "not a standalone clone" | "not a plain directory within the cleanup root" => "not_clone",
        "missing or invalid Cargo cache tag"
        | "Cargo cache retained"
        | "target contains tracked or non-ignored files" => "unverified_cache",
        "nested Git repository retained" | "nested Git repository cannot be verified" => {
            "nested_repository"
        }
        "cleanup budget exhausted" => "budget",
        _ if error.kind() == io::ErrorKind::NotFound => "missing",
        _ => "other",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Keep full outcomes on disk and bound journal text even for JSON control characters.
    #[test]
    fn hand_writer_summary_keeps_ten_largest_and_counts_all_reasons() {
        let state = tempfile::tempdir().unwrap();
        let mut report = Report {
            dry_run: true,
            ..Report::default()
        };
        for bytes in 0..25 {
            let path = format!("path-{bytes}-{}", "\u{1}".repeat(3500));
            report
                .actions
                .push(format!("would remove {path} bytes={bytes}"));
            report.skipped.push(path.clone());
            report.automatic.removed.push(Removal { path, bytes });
        }
        report.automatic.kept_counts.insert("dirty_checkout", 25);
        AutomaticDetails::persist(&mut report, state.path(), "hand-writer-reap.json").unwrap();
        let summary = hand_writer_summary(&report);
        assert_eq!(summary["kept_counts"]["dirty_checkout"], 25);
        let top = summary["top_by_size"].as_array().unwrap();
        assert_eq!(top.len(), 10);
        assert_eq!(top[0]["bytes"], 24);
        assert_eq!(top[9]["bytes"], 15);
        assert!(summary.to_string().len() < 48000);
        let file = summary["report_file"].as_str().unwrap();
        let full: Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
        assert_eq!(full["details"]["removed"].as_array().unwrap().len(), 25);
        assert_eq!(full["report"]["skipped"].as_array().unwrap().len(), 25);
    }
}
