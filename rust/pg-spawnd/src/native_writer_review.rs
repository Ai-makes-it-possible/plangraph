//! Native writer reviews, short gates and exact-head evidence.
use super::{context, review_group, review_route::ReaderSettings, Host};
use crate::native_review_verdict::review_record_answer;
#[cfg(test)]
pub(crate) use crate::native_review_verdict::review_verdict;
use crate::native_writer::Driver;
use pg_worker_core::review_split::REVIEW_OUTPUT_SECTION;

#[path = "native_writer_review_findings.rs"]
mod findings;
pub(crate) use findings::dispositions as finding_dispositions;
#[path = "native_writer_review_join.rs"]
mod join;
#[path = "native_writer_review_launch.rs"]
pub(super) mod launch;
#[path = "native_writer_review_scopes.rs"]
mod scopes;
use scopes::Comparison;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

pub(super) use pg_spawnd::head_gate::scrub_words;
#[rustfmt::skip]
pub(super) fn native_skips(stdout: &str, stderr: &str) -> String {
    const CODEX: [&str; 3] = [
        "codex_readiness::tests::workspace_write_commit_passes_in_the_real_sandbox_when_it_can_start",
        "native_writer_sandbox::tests::a_write_outside_the_named_roots_is_refused_in_a_fixture_run",
        "native_writer_sandbox::tests::a_writer_worktree_can_commit_with_the_named_git_directories",
    ];
    const WORKER: &str = "sigkill_mid_attempt_and_mid_timer_stays_pinned reason=requires_temporal_deployment_fixture";
    let rows: std::collections::BTreeSet<_> = stdout.lines().chain(stderr.lines()).filter_map(|line| {
        if line.strip_prefix("PG_FAST_CHECK_SKIP ") == Some(WORKER) {
            return Some(format!("skip {WORKER}\n"));
        }
        let node = line.strip_prefix("test ")?.strip_suffix(" ... ignored, live host check requiring a working Codex sandbox")?;
        CODEX.contains(&node).then(|| format!("skip {node} reason=requires_real_codex_sandbox\n"))
    }).collect();
    format!("skips {}\n{}", rows.len(), rows.into_iter().collect::<String>())
}

/// The diff base of a review card: the previous review's head when the head moved on, else
/// the batch base. A re-review of the same head (after a refuted finding) would otherwise
/// ask for the empty delta head..head.
pub(super) fn review_diff_base<'a>(
    base: &'a str,
    head: &str,
    previous: Option<(&'a str, &str)>,
) -> &'a str {
    previous
        .map(|p| p.0)
        .filter(|prev| *prev != head)
        .unwrap_or(base)
}

/// Native review prompts start with tool instructions, then a separately delimited
/// skill, then the versioned brief. The spawner drops the first two blocks for inline seats.
pub(super) const TOOLS_ONLY_OPEN: &str = "[tools-only]";
pub(super) const TOOLS_ONLY_CLOSE: &str = "[/tools-only]";

/// Oldest-first Git records pair the commit body with its Plan-Item trailer values.
fn skipped_items(brief: &str, log: &str) -> Vec<String> {
    let keys = context::item_keys(brief);
    let mut skipped = BTreeMap::new();
    let mut records = log.split_terminator('\0');
    while let (Some(body), Some(trailers)) = (records.next(), records.next()) {
        for line in body.lines() {
            let Some((key, reason)) = line
                .strip_prefix("SKIPPED ")
                .and_then(|s| s.split_once(' '))
            else {
                continue;
            };
            let reason = reason.trim();
            if keys.binary_search_by(|item| item.as_str().cmp(key)).is_ok()
                && !reason.is_empty()
                && !reason.chars().any(char::is_control)
            {
                skipped.insert(key, format!("SKIPPED {key} {reason}"));
            }
        }
        for key in trailers.lines() {
            skipped.remove(key.trim());
        }
    }
    skipped.into_values().collect()
}

impl Host {
    pub(super) fn review_delta_base<'a>(
        &self,
        base: &'a str,
        head: &str,
        previous: Option<(&'a str, &str)>,
    ) -> &'a str {
        review_diff_base(
            base,
            head,
            previous.filter(|(prev, _)| {
                self.git(&["merge-base", "--is-ancestor", prev, head])
                    .is_ok()
            }),
        )
    }
    /// Bound the post-check change against the accepted commit and its protected paths.
    pub(super) fn check_fix_within_review(
        &self,
        accepted: &str,
        fixed: &str,
    ) -> Result<bool, String> {
        let oid =
            |value: &str| value.len() == 40 && value.bytes().all(|byte| byte.is_ascii_hexdigit());
        if !oid(accepted) || !oid(fixed) {
            return Ok(false);
        }
        let ancestry = self.git_output(&[
            "--no-replace-objects",
            "merge-base",
            "--is-ancestor",
            accepted,
            fixed,
        ])?;
        match ancestry.status.code() {
            Some(0) => {}
            Some(1) => return Ok(false),
            _ => {
                return Err(format!(
                    "git merge-base: {}",
                    String::from_utf8_lossy(&ancestry.stderr).trim()
                ))
            }
        }
        let source = self.git(&[
            "--no-replace-objects",
            "show",
            &format!("{accepted}:tools/ci_commit_gate.py"),
        ])?;
        let patterns = pg_spawnd::brief_gate_paths::parse(&source)?;
        let mut protected = vec![
            "--no-replace-objects",
            "diff",
            "--name-only",
            "--no-renames",
            accepted,
            fixed,
            "--",
        ];
        protected.extend(patterns.iter().map(String::as_str));
        if !self.git(&protected)?.is_empty() {
            return Ok(false);
        }
        let stats = self.git(&[
            "--no-replace-objects",
            "diff",
            "--numstat",
            "-z",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            accepted,
            fixed,
            "--",
        ])?;
        let lines = stats.split_terminator('\0').try_fold(0usize, |total, row| {
            let mut columns = row.splitn(3, '\t');
            let added = columns.next()?.parse::<usize>().ok()?;
            let removed = columns.next()?.parse::<usize>().ok()?;
            columns.next()?;
            total.checked_add(added)?.checked_add(removed)
        });
        Ok(lines.is_some_and(|total| total <= 50))
    }

    /// Fast-checks stamp of `head`, in the worktree's own git directory.
    pub(super) fn stamp(&self, head: &str) -> Result<PathBuf, String> {
        if head.len() != 40 || !head.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("invalid head".into());
        }
        let gitdir = self.git(&["rev-parse", "--absolute-git-dir"])?;
        Ok(Path::new(&gitdir).join("fast-checks").join(head))
    }
    /// The repository's seconds-fast gates present in the checkout: file size, new-code
    /// language, changelog/docs, commit trailers and, with a words file, the private scrub;
    /// the result is their combined output.
    #[cfg(test)]
    pub(super) fn checks(&self) -> Result<String, String> {
        self.checks_run(None).map(|(log, _)| log)
    }
    pub(super) fn gates_with_scrub(&mut self, scrub: Option<&Path>) -> Result<(), String> {
        let _guard = self.lock_worktree(super::lease_wait::Needs {
            policy: self.gates_need_policy_lease(),
            ..Default::default()
        })?;
        self.git(&["diff", "--exit-code", "HEAD", "--"])?;
        self.checks_run(scrub).map(|_| ())
    }
    /// The gates' output and one receipt check per gate that ran (a failing gate is an error).
    pub(super) fn checks_run(
        &self,
        words: Option<&Path>,
    ) -> Result<(String, Vec<pg_worker_core::fast_check_stamp::Check>), String> {
        if let Ok(record) = super::commands::read_record(&self.record_path) {
            if let Some(failure) = record["gitconfig_gate_failure"].as_str() {
                return Err(failure.into());
            }
        }
        let pin = self.base_pin();
        let head = self.git(&["rev-parse", "HEAD"])?;
        let keys = crate::native_writer_scope::trailer_keys(&self.record_path, &self.brief)?;
        let gate = pg_spawnd::head_gate::Gate {
            cwd: &self.cwd,
            base: &pin,
            head: &head,
            keys: &keys,
            words,
        };
        pg_spawnd::head_gate::run_with(
            &gate,
            |program| self.command(program),
            |command| {
                #[cfg(target_os = "linux")]
                if self.cwd.join("rust/pg-policy/Cargo.toml").is_file() {
                    let build = self.cargo_build()?;
                    if let Some(slot) = self.cargo_slot.get() {
                        super::cargo::configure_build(command, &build, &slot.path)?;
                        return Ok(None);
                    }
                    super::cargo::configure_build(command, &build, &build.primary)?;
                    let lease = self
                        .wait_for_cargo_lease(&build.primary, || {
                            pg_worker_core::cargo_cache::build_writer_lease(&build, &build.primary)
                        })
                        .map_err(|e| format!("check_new_code_lang.py: {e}"))?;
                    return Ok(Some(Box::new(lease)));
                }
                let _ = command;
                Ok(None)
            },
        )
    }

    /// Item-context evidence of the versioned review brief, from the writer brief and the
    /// exact diff: item keys, whole done criteria, invariants, both SHAs, the public symbols
    /// the diff adds with their first callers, and the exact-head check and session logs.
    fn brief_context(&self, base: &str, head: &str) -> Value {
        let mut context = json!({"base_sha": base, "head_sha": head});
        let keys = context::item_keys(&self.brief);
        if !keys.is_empty() {
            context["item_key"] = json!(keys.join(", "));
        }
        if let Some(done) = context::done_criteria(&self.brief) {
            context["done_criteria"] = json!(done);
        }
        if let Some(invariants) = context::invariants(&self.brief) {
            context["invariants"] = json!(invariants);
        }
        let diff = self.git(&["diff", "-U0", base, head]).unwrap_or_default();
        let symbols = context::changed_symbols(&diff, &|path| {
            self.git(&["show", &format!("{head}:{path}")]).ok()
        });
        if !symbols.is_empty() {
            let names: Vec<&str> = symbols.iter().map(|s| s.name.as_str()).collect();
            context["public_symbols"] = json!(names.join(", "));
            let callers: Vec<String> = symbols
                .iter()
                .filter_map(|symbol| {
                    let grep = self
                        .git(&["grep", "-n", "-w", "--", &symbol.name, "--", "*.rs", "*.py"])
                        .unwrap_or_default();
                    context::callers_line(symbol, &grep)
                })
                .collect();
            if !callers.is_empty() {
                context["callers"] = json!(callers.join("\n"));
            }
        }
        let mut logs = Vec::new();
        if let Ok(stamp) = self.stamp(head) {
            logs.push(format!(
                "fast checks (exact head): {}",
                stamp.with_extension("log").display()
            ));
        }
        if let Ok(stamp) = self.stamp(head) {
            let excerpt = stamp.with_extension("session.log");
            if excerpt.is_file() {
                logs.push(format!(
                    "writer session of the turns that produced this head, with their cargo runs: {}",
                    excerpt.display()
                ));
            }
        }
        if !logs.is_empty() {
            context["test_output_paths"] = json!(logs.join("; "));
        }
        context
    }
    /// Copies the part of the writer session log written since the previous stamped head to
    /// `<stamp>.session.log`: the turns, with their cargo runs, that produced this head. No
    /// session log, no excerpt.
    pub(super) fn session_excerpt(&self, stamp: &Path) -> Result<(), String> {
        let Some(session) = self.record_path.parent().map(|d| d.join("native.log")) else {
            return Ok(());
        };
        let Ok(data) = fs::read(&session) else {
            return Ok(());
        };
        let marker = stamp.with_file_name("session-offset");
        let from: usize = fs::read_to_string(&marker)
            .ok()
            .and_then(|text| text.trim().parse().ok())
            .unwrap_or(0);
        fs::write(
            stamp.with_extension("session.log"),
            &data[from.min(data.len())..],
        )
        .map_err(|e| e.to_string())?;
        fs::write(&marker, data.len().to_string()).map_err(|e| e.to_string())
    }
    /// Review prompt for `head`: review skill, writer brief, diff range (the delta from the
    /// previous review's head when it is an ancestor) and the required closing lines.
    pub(super) fn review_prompt(
        &mut self,
        (base, diff_base): (&str, &str),
        head: &str,
        previous: Option<(&str, &str)>,
        families: &[String],
        versioned: &str,
        skill: &str,
    ) -> Result<String, String> {
        pg_spawnd::batch_writer_brief::ensure_expanded(versioned)?;
        pg_spawnd::batch_writer_brief::ensure_expanded(&self.brief)?;
        let skill_block = if skill.is_empty() {
            String::new()
        } else {
            format!("[review-skill]\n{skill}\n[/review-skill]\n\n")
        };
        let mut prompt = format!("{TOOLS_ONLY_OPEN}Your working directory is a disposable checkout of the head under review (no push). Open callers, tests and docs to verify each finding; run read-only commands and the tests a finding depends on; never edit. Run Cargo tests only when the review sandbox supplies CARGO_TARGET_DIR. To read the review diff, run:\ngit diff {diff_base} {head}\n{TOOLS_ONLY_CLOSE}\n\n{skill_block}{versioned}\n\nWriter brief (item keys and Done-when lines):\n{}\n\nWriter families of {base}..{head} (every one is excluded from this review): {}.\n", self.brief, families.join(", "));
        let required_tests = self.tests_for_head(base, head)?;
        let mut inventory = String::new();
        pg_spawnd::batch_writer_brief::include_required_tests(&mut inventory, &required_tests)?;
        prompt.push_str(&inventory);
        let messages = self.git(&[
            "log",
            "--reverse",
            "--topo-order",
            "-z",
            "--format=%B%x00%(trailers:key=Plan-Item,valueonly,unfold)",
            &format!("{base}..{head}"),
        ])?;
        let skipped = skipped_items(&self.brief, &messages);
        if !skipped.is_empty() {
            prompt.push_str("Writer-reported skipped items from the committed range:\n");
            prompt.push_str(&skipped.join("\n"));
            prompt.push_str("\n\n");
        }
        if let Some((previous, _)) = previous.filter(|(previous, _)| {
            *previous != head
                && self.review_delta_base(base, head, Some((previous, ""))) == *previous
        }) {
            let fixes = self.git(&[
                "--no-replace-objects",
                "rev-list",
                "--first-parent",
                "--no-merges",
                "--reverse",
                "--end-of-options",
                &format!("{previous}..{head}"),
            ])?;
            if !fixes.is_empty() {
                prompt.push_str("Writer fix commits in first-parent order\n");
                for commit in fixes.lines() {
                    prompt.push_str(&format!("- {commit}\n"));
                }
                prompt.push_str("\nUse these commits to identify the writer's fixes. The comparison diff also supplies context for those fixes.\n\n");
            }
        }
        match previous {
            Some((prev, text)) if prev == head => prompt.push_str(&format!("This is a later round on the same head {head}: the previous review judged it. Check the writer response and current evidence. Review the whole change {base}..{head} and check that every earlier HIGH and MED finding is fixed or refuted with evidence.\n----- previous review -----\n{text}\n----- end of previous review -----\n")),
            Some((prev, text)) if prev == diff_base => prompt.push_str(&format!("This is a later round: the previous review judged head {prev} (its text follows). Review the delta {prev}..{head}, check that every earlier HIGH and MED finding is fixed or refuted with evidence, and judge the whole change {base}..{head} where the delta touches it.\n----- previous review -----\n{text}\n----- end of previous review -----\n")),
            Some((prev, text)) => prompt.push_str(&format!("The previous review judged head {prev}. Review the whole change {base}..{head} from the recorded destination and check that every earlier HIGH and MED finding is fixed or refuted with evidence.\n----- previous review -----\n{text}\n----- end of previous review -----\n")),
            None => prompt.push_str(&format!("The diff is base {base}..head {head}.\n")),
        }
        prompt.push_str(&format!("{REVIEW_OUTPUT_SECTION}Name each finding as file:line and end it with ` - ENTRY POINT path:line` naming the caller or command that triggers the defect. If the comparison touches guarded paths, include GUARDED PATHS: followed by what is added and why only that addition can get through. Include one TEST-GAMING: line and a FILES READ: line using the seat's required formats. If a command is refused, write `TESTS: none: <what was refused>` and vote on the head you read: the driver runs the affected checks on it and records the gap. A vote without access to the repository or to tools does not count. End with the line HEAD: {head} and then the line VERDICT: ACCEPT or VERDICT: REQUEST_CHANGES.\n"));
        Ok(prompt)
    }
    /// Review the checked range in disposable spawner workspaces and join every required verdict.
    pub(super) fn review_run(
        &mut self,
        head: &str,
        previous: Option<&Value>,
    ) -> Result<Value, String> {
        let writer = crate::records::read_record_file(&self.record_path).ok();
        let publication = writer
            .as_ref()
            .filter(|writer| {
                writer["run_kind"] == "native-codex" && writer["review_base"]["head"] == head
            })
            .map(|writer| {
                crate::native_writer::review_record::vote_repository(&self.repo)
                    .map(|repo| (writer, repo))
            })
            .transpose()?;
        let result = self.review_round_result(head, previous);
        if let Some((writer, repository)) = publication {
            let failure;
            let evidence = match &result {
                Ok(result) => result,
                Err(reason) => {
                    failure = json!({"status":"refused","reason":reason});
                    &failure
                }
            };
            crate::native_writer::review_record::save_vote(
                &self.state,
                repository,
                writer,
                head,
                evidence,
            )?;
        }
        result
    }

    /// Run a round before projecting its seats into the chain.
    fn review_round_result(
        &mut self,
        head: &str,
        previous: Option<&Value>,
    ) -> Result<Value, String> {
        let readers = ReaderSettings::load()?;
        let base = self.git(&["rev-parse", &format!("{}^{{commit}}", self.base_pin())])?;
        let base = base.as_str();
        let prev =
            previous.and_then(|review| Some((review["head"].as_str()?, review["text"].as_str()?)));
        let writer = match crate::records::read_record_file(&self.record_path) {
            Ok(record) if record.is_object() => record,
            #[cfg(test)]
            Err(_)
                if !self.record_path.exists()
                    && !self
                        .record_path
                        .with_file_name("native-request.json")
                        .exists() =>
            {
                json!({})
            }
            Ok(_) => return Err("native writer record must contain an object".into()),
            Err(error) => return Err(error.into_error_data().message.into_owned()),
        };
        let readiness = &writer["review_ready"];
        let admitted = if readiness["head"] == head && readiness["status"] == "passed" {
            readiness
        } else {
            &writer["fast_checks"]
        };
        let checked = &admitted["review_base"];
        let diff_base = if checked.is_null() && writer["review_base"]["upstream_floor"].is_null() {
            self.review_delta_base(base, head, prev)
        } else {
            if checked != &writer["review_base"]
                || checked["head"] != head
                || checked["base"] != base
                || checked["observed_main"]
                    != self.git(&["rev-parse", "--verify", "refs/remotes/origin/main"])?
            {
                return Ok(json!({"status":"base_stale", "head":head,
                    "reason":"base_stale: native review basis changed after preparation"}));
            }
            checked["diff_base"]
                .as_str()
                .ok_or("checked review delta missing")?
        };
        let finished_rounds = writer["reviews"].as_array().map_or(0, Vec::len);
        let epoch = writer["review_epoch"].as_u64().unwrap_or_default();
        let pending = if finished_rounds == 0 && epoch == 0 && previous.is_none() {
            // Keep the original wait location for the first review of a saved run.
            if checked.is_null() {
                self.reviews.join(format!("late-review-{head}.json"))
            } else {
                let digest = Sha256::digest(checked.to_string().as_bytes());
                self.reviews
                    .join(format!("late-review-{head}-{digest:x}.json"))
            }
        } else {
            let generation = json!([
                checked,
                diff_base,
                previous.map(|row| &row["run_id"]),
                finished_rounds,
                epoch
            ]);
            let digest = Sha256::digest(generation.to_string().as_bytes());
            self.reviews
                .join(format!("late-review-{head}-{digest:x}.json"))
        };
        self.reviews_started = self.reviews_started.max(finished_rounds) + 1;
        let tag = format!("{}-{}", &head[..8.min(head.len())], self.reviews_started);
        fs::create_dir_all(&self.reviews).map_err(|e| e.to_string())?;
        let skill = self.skill("review").unwrap_or_default();
        let trusted_python = || {
            let mut python =
                pg_worker_core::writer_families::python_command(self.python_src.as_deref());
            python.env("PATH", &self.tool_path);
            python
        };
        let upstream: Vec<_> = [
            checked["upstream_floor"].as_str(),
            checked["observed_main"].as_str(),
        ]
        .into_iter()
        .flatten()
        .collect();
        let commits = pg_worker_core::writer_families::commit_families_excluding(
            &self.cwd,
            base,
            head,
            &upstream,
            &[super::WRITER_MODEL],
            &trusted_python,
        )?;
        let (families, mut scopes) = self.review_commit_scopes(base, head, &upstream, commits)?;
        let max_min = 60_u32;
        let brief_keys = context::item_keys(&self.brief);
        let item = writer["item_key"].as_str().or(match brief_keys.as_slice() {
            [key] => Some(key.as_str()),
            _ => None,
        });
        let mut card = json!({"estimate_tokens":300000, "max_min":max_min, "stall_min":20,
            "repository_review_required":true, "review_workspace":true,
            "native_writer_run":self.run_id,
            "diff_ref":{"repo":self.repo, "base":diff_base, "head":head}});
        self.apply_review_card_policy(&writer, &mut card, &readers)?;
        if self.review_override.is_some() && super::review_route::requires_pair(&card) {
            return Err("review_leg_conflicts_with_required_review_pair".into());
        }
        if let Some(item) = item {
            card["item_key"] = json!(item);
        }
        card["native_review_items"] = writer
            .get("item_keys")
            .cloned()
            .unwrap_or_else(|| json!(brief_keys));
        if let Some(reader_owner) = writer.get("host").filter(|host| host.is_string()) {
            card["native_review_owner"] = reader_owner.clone();
        }
        let folder = self
            .record_path
            .parent()
            .ok_or("record directory missing")?
            .to_path_buf();
        card["native_review_ticket"] =
            json!(crate::review_test_evidence::issue_ticket(&folder, head)
                .map_err(|error| format!("review ticket: {error}"))?);
        if self.lab.enabled {
            self.lab_review_card(&mut card, diff_base, head)?;
        }
        let review_command = |mut command: std::process::Command| {
            if let Some(host) = writer["host"].as_str().filter(|host| !host.is_empty()) {
                command
                    .env("PLANGRAPH_HOST_NAME", host)
                    .env("PLANGRAPH_HOST", host);
                // Only the owning host has the proof for a head that needs an ancestry exception.
                let basis = &writer["review_base"];
                if basis["head"] == head
                    && matches!(basis["mode"].as_str(), Some("current" | "rebased"))
                {
                    command.env_remove("PLANGRAPH_PLACED_HOST");
                } else {
                    command.env("PLANGRAPH_PLACED_HOST", host);
                }
            }
            command
        };
        // Fixed prefix, the review skill as rules and the item context of the versioned
        // review brief, from the one renderer; the context carries the actual evidence.
        let mut context = self.brief_context(base, head);
        context["writer_run"] = json!({
            "review_dir": self.reviews,
            "writer_status_path": writer.get("writer_status_path"),
            "writer_slices_path": writer.get("writer_slices_path"),
        });
        let versioned =
            pg_worker_core::writer_families::render_review_brief(&context, "", &trusted_python)?;
        let mixed = !scopes.is_empty();
        let door_paths = if mixed
            && !self
                .git(&[
                    "ls-tree",
                    "--name-only",
                    base,
                    "--",
                    "tools/ci_commit_gate.py",
                ])?
                .is_empty()
        {
            let source = self.git(&["show", &format!("{base}:tools/ci_commit_gate.py")])?;
            Some(pg_worker_core::gate_path_tables::DoorPaths::read(&source)?)
        } else {
            None
        };
        let split =
            !mixed && pg_worker_core::review_split::needs_review_parts(&self.cwd, base, head)?;
        if split {
            card["diff_ref"]["base"] = json!(base);
            if readers.ordered() {
                card["native_writer_review_order"] = json!(readers.order());
            }
            card["review_criteria_digest"] =
                json!(pg_worker_core::review_split::digest(self.brief.as_bytes()));
            if let Some((previous_head, _)) =
                prev.filter(|(previous_head, _)| *previous_head != head)
            {
                card["review_previous_head"] = json!(previous_head);
            }
            let mut prompt =
                self.review_prompt((base, base), head, prev, &families, &versioned, &skill)?;
            if let Some((_, text)) = prev {
                findings::append_protocol(&mut prompt, text);
                card["review_disposition_count"] = json!(findings::disposition_count(text));
            }
            use pg_worker_core::review_split::ReviewPartsError;
            let group = match pg_worker_core::review_split::dispatch_review_parts_typed(
                &self.cwd,
                card,
                &prompt,
                &families,
                u64::from(max_min) * 60,
                false,
            ) {
                Ok(group) => group,
                Err(ReviewPartsError::Refused(cause)) => {
                    let next = cause
                        .reasons
                        .iter()
                        .filter_map(|row| {
                            ["limited_until", "reset_at", "next_try"]
                                .iter()
                                .find_map(|field| row[field].as_f64())
                        })
                        .min_by(f64::total_cmp);
                    return Ok(json!({"status":"deferred_to_batch_seat","head":head,
                        "comparison_base":base,"reason":cause.reason,"causes":cause.reasons,
                        "next_try":next
                            .unwrap_or_else(|| pg_worker_core::run::finalize::now() + 60.0)}));
                }
                Err(error) => return Err(error.into()),
            };
            let paths = crate::review_citation::diff_paths(&self.cwd, Some(base), head);
            let mut result = review_group::verdict(
                &self.state,
                &group,
                head,
                &paths,
                &families,
                self.python_src.as_deref(),
            )?;
            if let Some((_, text)) = prev {
                findings::preserve(&mut result, text, &self.reviews, &tag)?;
            }
            return Ok(result);
        }
        if !mixed {
            scopes.push(scopes::CommitScope {
                base: diff_base.into(),
                head: head.into(),
                families: families.clone(),
                merge: false,
                commits: Vec::new(),
            });
        }
        let mut results = Vec::new();
        for scope in &scopes {
            let mut scoped_card = card.clone();
            let admission_head = &scope.head;
            let local = mixed
                && !checked.is_null()
                && (scope.merge
                    || checked["observed_main"].as_str().is_some_and(|main| {
                        !pg_worker_core::git::merges_cleanly(
                            &self.cwd,
                            main,
                            &scope.head,
                            std::time::Duration::from_secs(10),
                        )
                    }));
            let mut prompt = self.review_prompt(
                (if mixed { &scope.base } else { base }, &scope.base),
                &scope.head,
                prev,
                &scope.families,
                &versioned,
                &skill,
            )?;
            if mixed {
                scoped_card["diff_ref"]["base"] = json!(scope.base);
                scoped_card["diff_ref"]["head"] = json!(scope.head);
                scoped_card["native_review_exact_head"] = json!(head);
                scoped_card["native_review_remerge"] = json!(scope.merge);
                if !local && (scope.head != head || scope.base != diff_base) {
                    let card = scoped_card.as_object_mut().unwrap();
                    card.remove("native_writer_run");
                    card.remove("item_key");
                    card.insert("native_review_driver".into(), json!(self.run_id));
                }
                if self.lab.enabled {
                    self.lab_review_card(&mut scoped_card, &scope.base, &scope.head)?;
                }
                let change = if scope.merge {
                    format!(
                        "Inspect the merge's own changes using git show --remerge-diff {}.",
                        scope.head
                    )
                } else {
                    format!(
                        "Inspect the assigned commits from {} through {}.",
                        scope.commits[0], scope.head
                    )
                };
                let note = format!("
{change} This assignment contributes to the full change {base}..{head}. Inspect interfaces and affected callers at the full head when available, and report only defects attributable to your assignment and its interactions.
");
                prompt = prompt.replacen(TOOLS_ONLY_CLOSE, &format!("{note}{TOOLS_ONLY_CLOSE}"), 1);
            }
            if let Some((_, text)) = prev {
                findings::append_protocol(&mut prompt, text);
            }
            let paths = if scope.merge {
                crate::review_citation::remerge_paths(&self.cwd, &scope.head)
            } else {
                crate::review_citation::diff_paths(&self.cwd, Some(&scope.base), &scope.head)
            };
            let guarded = mixed
                && paths.iter().any(|path| {
                    pg_worker_core::gate_path_tables::normalize_path(path).is_some_and(|path| {
                        path.starts_with(".github/")
                            || path.starts_with("deploy/")
                            || matches!(
                                path.as_str(),
                                "tools/new_code_allowlist.txt" | ".filesize-allow"
                            )
                            || door_paths
                                .as_ref()
                                .is_some_and(|doors| doors.matches(&path))
                    })
                });
            if scope.merge {
                let configured = scoped_card["paths"]
                    .as_array()
                    .or_else(|| scoped_card["write_set"].as_array());
                let paths: Vec<_> = configured
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .chain(paths.iter().map(String::as_str))
                    .collect();
                scoped_card["paths"] = json!(paths);
            }
            if mixed {
                scoped_card["native_review_ticket"] = json!(
                    crate::review_test_evidence::issue_ticket(&folder, &scope.head)
                        .map_err(|error| format!("review ticket: {error}"))?
                );
            }
            let result = self.review_comparison(
                Comparison {
                    card: &scoped_card,
                    range: (&scope.base, &scope.head),
                    admission_head,
                    paths: &paths,
                    local,
                    families: if guarded { &families } else { &scope.families },
                    readers: &readers,
                    prompt: &prompt,
                    pending: &pending,
                    tag: &tag,
                    max_min,
                    mixed,
                },
                review_command,
            );
            match result {
                Ok(result)
                    if matches!(
                        result["verdict"].as_str(),
                        Some("ACCEPT" | "REQUEST_CHANGES")
                    ) =>
                {
                    results.push(result);
                }
                other => {
                    let mut result =
                        scopes::finish_partial(head, results, other, &self.reviews, &tag, mixed)?;
                    if let Some((_, text)) = prev {
                        findings::preserve(&mut result, text, &self.reviews, &tag)?;
                    }
                    return Ok(result);
                }
            }
        }
        if let Some(observed) = checked["observed_main"].as_str() {
            if self.git(&["rev-parse", "--verify", "refs/remotes/origin/main"])? != observed {
                return Ok(json!({"status":"base_stale", "head":head,
                    "reason":"base_stale: native review basis changed during review"}));
            }
        }
        let mut result = if mixed {
            scopes::join_comparisons(head, results, &self.reviews, &tag, true)?
        } else {
            results.pop().ok_or("review did not return a verdict")?
        };
        if let Some((_, text)) = prev {
            findings::preserve(&mut result, text, &self.reviews, &tag)?;
        }
        Ok(result)
    }
}
pub(crate) fn review_record_verdict(
    state: &Path,
    record: &Value,
    head: &str,
    paths: &[String],
    expected_leg: Option<&str>,
) -> Result<Value, String> {
    if record["review_group"]["manifest_digest"].is_string() {
        return Err("a split review seat requires a joined receipt".into());
    }
    scoped_review_record_verdict(state, record, head, paths, expected_leg)
}

/// Validate the native decision using the saved run's guard and exact-head report.
pub(super) fn scoped_review_record_verdict(
    state: &Path,
    record: &Value,
    head: &str,
    paths: &[String],
    expected_leg: Option<&str>,
) -> Result<Value, String> {
    let text = review_run_text(state, record)?;
    scoped_review_answer_verdict(record, text, head, paths, expected_leg)
}

/// Apply the native verdict checks to the answer already verified for this evaluation.
pub(super) fn scoped_review_answer_verdict(
    record: &Value,
    mut text: String,
    head: &str,
    paths: &[String],
    expected_leg: Option<&str>,
) -> Result<Value, String> {
    if record["head_sha"] != head || !record["host"].as_str().is_some_and(|host| !host.is_empty()) {
        return Err("review worker returned no exact-head receipt with host".into());
    }
    let chosen = &record["chosen_leg"];
    if let Some(leg) = expected_leg {
        if chosen["id"] != leg {
            return Err(format!("review leg differs from requested leg {leg}"));
        }
    }
    if crate::review_test_evidence::tests_line(&text).is_none_or(str::is_empty) {
        text.insert_str(0, "TESTS: none: reviewer supplied no test result\n");
    }
    let mut verdict = if matches!(
        chosen["tool_mode"].as_str(),
        Some("prompt-only" | "inline-only")
    ) {
        json!({"verdict":"no_verdict","status":"no_verdict",
               "reason":"repository_review_tools_unavailable","head":head,"text":text})
    } else {
        review_record_answer(record, &text, head, paths)
    };
    // The driver runs the affected checks on the accepted head itself, so a seat that could not
    // run them still votes on what it read; the record keeps the gap.
    if verdict["verdict"] == "ACCEPT" {
        if let Some(gap) = crate::review_test_evidence::gap(&text) {
            verdict["test_gap"] = json!(gap);
        }
    }
    verdict["files_read"] = json!(pg_worker_core::review_split::files_read_text(&text));
    verdict["vote_evidence"] = crate::native_writer::review_record::seat_evidence(&text);
    verdict["run_id"] = record["run_id"].clone();
    verdict["leg"] = chosen["id"].clone();
    verdict["harness"] = chosen["harness"].clone();
    verdict["host"] = record["host"].clone();
    if let Some(item) = record["item_key"].as_str() {
        verdict["item_key"] = json!(item);
    }
    if verdict["verdict"] == "ACCEPT" {
        verdict["accepted_at"] = record["ended"].as_f64().map_or_else(
            || json!(chrono::Utc::now().to_rfc3339()),
            |ended| json!(ended),
        );
    }
    Ok(verdict)
}

/// Spawner CLI argv prefix for review runs; PLANGRAPH_NATIVE_REVIEW_CLI (a JSON string
/// array) replaces the default `python3 -m plangraph.spawner.cli`.
pub(super) fn review_cli() -> Result<Vec<String>, String> {
    match std::env::var("PLANGRAPH_NATIVE_REVIEW_CLI") {
        Ok(text) => serde_json::from_str::<Vec<String>>(&text)
            .ok()
            .filter(|argv| !argv.is_empty())
            .ok_or_else(|| {
                "PLANGRAPH_NATIVE_REVIEW_CLI must be a non-empty JSON string array".into()
            }),
        Err(_) => Ok(vec![
            if cfg!(windows) { "python" } else { "python3" }.into(),
            "-m".into(),
            "plangraph.spawner.cli".into(),
        ]),
    }
}
/// The run record a spawner CLI printed: the whole output, or its last top-level object.
pub(super) fn printed_record(stdout: &str) -> Option<Value> {
    serde_json::from_str::<Value>(stdout.trim())
        .ok()
        .or_else(|| {
            let start = stdout.rfind("\n{")? + 1;
            serde_json::from_str::<Value>(stdout[start..].trim()).ok()
        })
        .filter(|record| record["run_id"].is_string() || record["seat_group"].is_string())
}
/// Verify registered review answers before applying the native decision checks.
pub(crate) fn review_run_text(state: &Path, record: &Value) -> Result<String, String> {
    if let Some(error) = record["review_binding_error"].as_str() {
        return Err(error.to_owned());
    }
    if crate::checked_run_result::requires_checked(record) {
        return crate::result_owner::review_answer(state, record)
            .map(|answer| crate::review_artifacts::with_sandbox_test_status(record, answer));
    }
    if let Some(tail) = record["rendered_review_answer"].as_str().or_else(|| {
        (record["overflow_remote"] == true)
            .then(|| record["stdout_tail"].as_str().unwrap_or_default())
    }) {
        return Ok(crate::review_artifacts::with_sandbox_test_status(
            record,
            tail.to_owned(),
        ));
    }
    let rendered = crate::review_artifacts::review_text(state, record)
        .map_err(|_| "review run record unreadable".to_owned())?;
    let canonical = |text: &str| {
        text.lines().any(|line| {
            matches!(
                line.trim(),
                "VERDICT: ACCEPT" | "VERDICT: REQUEST_CHANGES" | "VERDICT: REJECT"
            )
        })
    };
    match record["stdout_tail"].as_str() {
        Some(tail) if !canonical(&rendered) && canonical(tail) => Ok(
            crate::review_artifacts::with_sandbox_test_status(record, tail.to_owned()),
        ),
        _ => Ok(rendered),
    }
}
