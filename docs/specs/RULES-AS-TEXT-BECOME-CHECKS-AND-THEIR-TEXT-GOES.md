# RULES-AS-TEXT-BECOME-CHECKS-AND-THEIR-TEXT-GOES

- plan_source. SHA-256 dc8c7310a7fb8fc6a4ef7c21e3affc39254dd3cb0bc5d13ab7df42b255cd5625 of the source summary in Decision sources, without its label or trailing newline.
- base commit. d6079b45e15632335fd2a23dee57d70511bb38c3
- card SHA-256. 0c3d705cc7494af3e414298a67f8bdb9b69a1bfc8b1f70f2139bb3a7cb3d1bc6
- tree SHA-256. 68fa51de93c89af7d70ffa088b2769bbd4e626ba8fefa25248c91dba742a65f1
- evidence_after_deploy. Retain the first baseline count and the named commit removing point 5's code and rows. Confirm the live registry exposes neither retired ID.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Enforce coverage of new mechanical rule text and retire the two checks for shared integration trains.

Serves. WISH-PIPELINE-RUNS-BY-ITSELF.

Chain. The committed docs gate checks new rule lines and the oversight registry removes obsolete trains.

Takes in. Versioned rules and the shrinking baseline.

Gives. Mechanical coverage validation and a weekly-count input.

Replaces. Text-only enforcement for new mechanical rules in scope.

## Decision sources

Source summary. O8 and O13 of pipeline-plan-1307, December 26. The remaining code note identifies one self-contained obsolete train-check retirement and a rule coverage ratchet.

Extend `rust/pg-policy/src/changelog_docs.rs::run` on the existing recorded base/head comparison. Scan operative prose and list rows in `AGENTS.md` and tracked skill Markdown for word-boundary never, must and always, excluding literal fenced examples. Each in-scope operative line ends with either `<!-- check: REPO/RELATIVE/PATH -->` (a tracked check or test file at the checked head) or `<!-- judgement: REASON -->` (nonblank single-line reason naming the human judgment needed). Parse that exact case-sensitive spelling and reject malformed, duplicate or combined markers, absolute paths and traversal. For check markers require a regular tracked file under an existing check/test source path; a skill or prose file cannot satisfy it. Pin the initial grandfather list to path plus normalized full-line identity and multiplicity. Require it to be a shrinking subset of its prior contents and remove obsolete entries as the text changes. A missing path is a refusal even if the line used to pass. Emit remaining unimplemented mechanical counts from the same inventory.

## State and ownership

Version the inventory alongside the check. Point 5 retires `landing.train-age` and `landing.train-provenance` together from the active Rust registry, config, tests and detection reference. On an ordinary runner pass with the shipped registry, settle open local findings with either retired ID as cleared in one Inbox Store edit, with a cleared timestamp and a terse retirement reason; preserve prior evidence, counts and acknowledgments. The explicit retired-ID list makes this idempotent across restarts. Unrelated missing, disabled or unavailable checks keep their own state. Preserve `land-train queue-admit` and `land-train finish` references until B4 renames them.

## Call paths

- E1. Run the ratchet from the Rust changelog/docs gate at `pg-policy/src/main.rs::main`. Retire both `oversight/checks/operational.rs::evaluate` branches and entries in `oversight/checks/mod.rs` and `checks.toml` in that change. Remove the two detection rows and the retired branches’ unused `trains`, `ready` and `ready_in_alpha` helpers from `oversight/checks/operational_sources.rs`. Replace the retired-label integration case in `tests/oversight_operational.rs` with a persisted lifecycle test.

## Reuse

Integrate the ratchet with `rust/worker-core/src/changelog_docs.rs::check` and reuse its `diff` and `git_bytes` for changed paths and immutable base/head reads. Put the rule parser alongside the shared check so `pg-policy/src/changelog_docs.rs::run` remains argument handling and report output. A mechanical check and the duplicated imperative text leave together in the change that introduces the check.

Add exact source mappings using `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`.

Register the source mapping `rust/worker-core/src/changelog_docs/rule_text.rs` to `docs/ci-gate.md` in its own fragment.

## Tests

- X1. E1, changed. cargo target pg-policy::changelog_docs::new_mechanical_rule_lines_need_a_check_or_judgement. Asserts B1's new and edited unowned text refusal, tracked or missing check paths, judgment and unchanged grandfather controls, and attempted allowlist growth.
- X2. E1, changed. cargo target plangraph-cli::oversight::config::retired_train_checks_are_absent_from_active_oversight. Asserts B1's both registry and detection rows gone, while active neighboring checks still resolve.

- X3. E1, changed. cargo target plangraph-cli::oversight_operational::retired_train_findings_clear_once_and_stay_closed_after_restart. Asserts B1's durable retirement across two ordinary runs with both old IDs and an unrelated open finding. The unrelated finding stays open and the old forced check is refused.

## Non-goals

Propose `RULES-IN-FORCE-LEAVE-OWNER-WAITS` for Keeper and page classification. Propose `LESSON-CLOSE-REQUIRES-MAIN-COMMIT-AND-TEST` for lesson evidence gating. Propose `RULE-COVERAGE-WEEKLY-COUNT` for the page and two weekly decreases. Propose `RECONCILE-PIPELINE-RULE-TEXT` for the rest of the 15-point ledger, keeping points 1–3 with B1, point 12 with each Python port and point 15 with B3. Verify recorded removals and obtain required decision rows before additional deletions. The 25 high-impact rules stay with B1–B7.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Enforce coverage of new mechanical rule text and retire the two checks for shared integration trains. | X1 X2 X3 |

Run the card check command and collect the evidence after deploy on the landed revision. Require green CI and review outside every writer family.

## Open questions

None.
