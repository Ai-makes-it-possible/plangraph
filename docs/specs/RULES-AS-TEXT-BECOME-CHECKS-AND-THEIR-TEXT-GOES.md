# RULES-AS-TEXT-BECOME-CHECKS-AND-THEIR-TEXT-GOES

- plan_source. SHA-256 dc8c7310a7fb8fc6a4ef7c21e3affc39254dd3cb0bc5d13ab7df42b255cd5625 of the source summary in Decision sources, without its label or trailing newline.
- base commit. d6079b45e15632335fd2a23dee57d70511bb38c3
- card SHA-256. c782703f38e4f08986e331774e65ab6fcbfde285e25b27b617fbd32493fd86a9
- tree SHA-256. b6826e0bb1d97fb9780687e8e9789d1f00a5a080927057dca640854bab6f201b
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

Extend `rust/pg-policy/src/changelog_docs.rs::run` on the existing recorded base/head comparison. Scan operative prose and list rows in `AGENTS.md` and tracked skill Markdown for word-boundary never, must and always, excluding literal fenced examples. Require a per-rule stable reference to a resolving tracked check path or an explicit judgement marker. Pin the initial grandfather list to path plus normalized full-line identity and multiplicity. Require it to be a shrinking subset of its prior contents and remove obsolete entries as the text changes. A missing path is a refusal even if the line used to pass. Emit remaining unimplemented mechanical counts from the same inventory.

## State and ownership

Version the inventory alongside the check. Point 5 retires `landing.train-age` and `landing.train-provenance` together from the active Rust registry, config, tests and detection reference. Retain historical findings as ended or acknowledged through the existing lifecycle, including when a publisher restarts. Preserve `land-train queue-admit` and `land-train finish` references until B4 renames them.

## Call paths

- E1. Run the ratchet from the Rust changelog/docs gate at `pg-policy/src/main.rs::main`. Retire both `oversight/checks/operational.rs::evaluate` branches and entries in `oversight/checks/mod.rs` and `checks.toml` in that change. Change only the two detection rows and associated tests for the retired checks.

## Reuse

Reuse the committed tree diff and source-path reader of `pg-policy/src/changelog_docs.rs`. A mechanical check and the duplicated imperative text leave together in the change that introduces the check.

Add exact source mappings using `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. `rust/pg-policy/src/rule_text.rs` maps to `docs/ci-gate.md`.

## Tests

- X1. E1, changed. cargo target pg-policy::changelog_docs::new_mechanical_rule_lines_need_a_check_or_judgement. Asserts B1's new and edited unowned text refusal, tracked or missing check paths, judgment and unchanged grandfather controls, and attempted allowlist growth.
- X2. E1, changed. cargo target plangraph-cli::oversight::config::retired_train_checks_are_absent_from_active_oversight. Asserts B1's both registry and detection rows gone, while active neighboring checks still resolve.

## Non-goals

Propose `RULES-IN-FORCE-LEAVE-OWNER-WAITS` for Keeper and page classification. Propose `LESSON-CLOSE-REQUIRES-MAIN-COMMIT-AND-TEST` for lesson evidence gating. Propose `RULE-COVERAGE-WEEKLY-COUNT` for the page and two weekly decreases. Propose `RECONCILE-PIPELINE-RULE-TEXT` for the rest of the 15-point ledger, keeping points 1–3 with B1, point 12 with each Python port and point 15 with B3. Verify recorded removals and obtain required decision rows before additional deletions. The 25 high-impact rules stay with B1–B7.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Enforce coverage of new mechanical rule text and retire the two checks for shared integration trains. | X1 X2 |

Run the card check command and collect the evidence after deploy on the landed revision. Require green CI and review outside every writer family.

## Open questions

None.
