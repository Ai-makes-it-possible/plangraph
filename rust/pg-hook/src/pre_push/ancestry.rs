//! Inspect only merges and side parents outside the published and recorded history.
use super::configured_output;
use std::collections::BTreeSet;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::Duration;

/// Run ancestry probes in the hook or caller's Git checkout.
pub(super) struct Git<'a>(pub Option<&'a Path>);

impl Git<'_> {
    /// Preserve Git hook variables when running in the hook's repository.
    pub(super) fn run(&self, args: &[&str]) -> std::io::Result<Output> {
        let mut command = Command::new("git");
        if let Some(directory) = self.0 {
            command.current_dir(directory);
        }
        configured_output(
            command
                .arg("--no-replace-objects")
                .args(args)
                .stdin(Stdio::null()),
            Duration::from_secs(30),
            Ok,
        )
    }

    /// A negative ancestry answer is distinct from an unavailable Git object.
    pub(super) fn contains(&self, tip: &str, commit: &str) -> Result<bool, &'static str> {
        let out = self
            .run(&["merge-base", "--is-ancestor", commit, tip])
            .map_err(|_| "git merge-base failed")?;
        match out.status.code() {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => Err("git merge-base failed"),
        }
    }

    /// Read every incoming merge, including octopus and nested merges.
    pub(super) fn pending(
        &self,
        head: &str,
        main: &str,
        launch: Option<&str>,
    ) -> Result<Vec<(String, String)>, &'static str> {
        let mut args = vec![
            "rev-list",
            "--min-parents=2",
            "--parents",
            head,
            "--not",
            main,
        ];
        args.extend(launch);
        let out = self.run(&args).map_err(|_| "git rev-list failed")?;
        if !out.status.success() {
            return Err("git rev-list failed");
        }
        let rows = std::str::from_utf8(&out.stdout).map_err(|_| "invalid git rev-list response")?;
        let mut checked = std::collections::BTreeMap::new();
        let mut pending = Vec::new();
        for row in rows.lines() {
            let mut fields = row.split_whitespace();
            let merge = fields.next().ok_or("invalid git rev-list response")?;
            for parent in fields.skip(1) {
                let foreign = match checked.get(parent) {
                    Some(&previous) => previous,
                    None => {
                        let safe = self.contains(main, parent)?
                            || match launch {
                                Some(launch) => self.contains(launch, parent)?,
                                None => false,
                            };
                        checked.insert(parent, !safe);
                        !safe
                    }
                };
                if foreign {
                    pending.push((merge.to_owned(), parent.to_owned()));
                }
            }
        }
        Ok(pending)
    }

    /// Reject incoming PR integrations and merges outside a writer's admitted history.
    pub(super) fn check(
        &self,
        head: &str,
        pending: &[(String, String)],
        heads: &BTreeSet<&str>,
        folded: &BTreeSet<&str>,
        writer: bool,
        report: impl Fn(&str),
    ) -> Result<i32, &'static str> {
        let mut foreign = Vec::new();
        for &tip in heads {
            if !self.contains(tip, head)? && !(folded.contains(tip) && self.contains(head, tip)?) {
                foreign.push(tip);
            }
        }
        let mut parent_prs = std::collections::BTreeMap::new();
        let mut code = 0;
        for (merge, parent) in pending {
            let prs = match parent_prs.entry(parent) {
                std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::btree_map::Entry::Vacant(entry) => {
                    let mut prs = Vec::new();
                    for &tip in &foreign {
                        if self.contains(tip, parent)? {
                            prs.push(tip);
                        }
                    }
                    entry.insert(prs)
                }
            };
            let mut is_open = false;
            for &tip in prs.iter() {
                // A merge already in the PR's history is common to both branches.
                if tip == parent || !self.contains(tip, merge)? {
                    is_open = true;
                    break;
                }
            }
            if is_open {
                report(&format!("{merge}: open_pr_merged {parent}"));
                code = 1;
            } else if writer {
                report(&format!("{merge}: merge parent {parent} is outside the writer launch base and published main"));
                code = 1;
            }
        }
        Ok(code)
    }
}
