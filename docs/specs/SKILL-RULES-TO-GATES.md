# SKILL-RULES-TO-GATES

- plan_source: Supplied Keeper digest for `plangraph:SKILL-RULES-TO-GATES`, pipeline plan S5; D-7207, D-7253 and D-7267 apply to implementation.
- base commit: `e75569ca387213a86155c6c1a8727b4f225d4b9a`
- card SHA-256: 20bb5362bc961ac70b24886c1ffc254426f864a1cc170a00cbae78ef90a10faa
- tree SHA-256: 68448ff4b30cf3600390773353671c92bb7b395cb467ec77c5bd61a61e8bea0c
- evidence_after_deploy: Publish the set-by-set disposition totals and one blocked production-path fixture with its corresponding valid case for every new gate. Retain the audit revision and gate test names in the disposition table.

## Objective

Convert the approved mechanical skill rules in S5 sets 2–5 into exercised production gates and track the disposition of every audited rule.

## Decision sources

- The Keeper digest records P10 and historical totals of 2,453 classified rules and 1,526 text-only rules. Use the stamped Keeper priority. The digest provides no numbered priority ruling. At the pinned base `docs/skills/rule-disposition.md:7` has the first rewrite table and `:106` lists its gaps. Keep `tests/test_skill_rule_disposition.py::test_table_has_88_unique_ids` green. `tools/skill-rules.py::check_files` and its `tools/preflight.py:768` caller validate syntax.
- Review r1 muse: rejected, the pipeline-plan rows at `plangraph-data:router/docs/decisions-log.md:6992` onward at data head `33476bb8` bind the older lettered answers and subsequent rulings, with no numbered match for the S5 priority increase. The spec uses the Keeper priority and drops the unverified decision label from its authority citation.
- Review r1 muse: rejected, `docs/skills/rule-disposition.md:7` provides the first rewrite set only. Public Git at the pinned base contains no rows for sets 2–5 and the supplied digest provides totals only. The exact audit and child write sets are an outstanding planner input. The parent owns the verified inventory and completion check.
- Use confirmed current policy when an audited rule moved or was amended. D-7267 replaces the alpha and beta flow with independent batch PRs, queue admission and delta review. Rules of judgment stay on cards, and superseded rules point to their decisions. D-7253 keeps skill-only changes on the fast path. Gate changes require the recorded gate authority before implementation. D-7207 governs any Python-owned rule that must move.

## State and ownership

The approved audit owns original rule IDs and set membership. Pin its revision, SHA-256 and actual per-set totals in the disposition guide when the planner supplies it. Normalize its public rows into `docs/skills/skill-rule-audit-s5.tsv` with header `rule_id set source_revision source_path source_line classification`. Use tabs and one record per rule. `classification` is `mechanical`, `judgment` or `superseded`. The table `docs/skills/rule-disposition-s5.tsv` has header `rule_id set disposition owner entry_point rust_test decision child_key`. Use `-` for an inapplicable field. Both tables contain the exact sets 2–5 rows, ordered by set and rule ID. Reserve room for the full 2,453-row historical inventory plus header in each generated data table. The actual row count is governed by the source manifest, independent of the proposed budget. Keep the fixed first-set table and link to the new data tables outside its rows.

A `code` row points to a real production gate and a named Rust test driving it. A `card` row names its responsible role and card entry point. A `retired` row cites its superseding decision. A `pending` row records any known owner and child key and fails completion. Require tests for current mechanical rows or a superseding decision that justifies changing that classification. The coverage check validates its evidence references and leaves the tables unchanged.

## Call paths

Add one `pg-policy --skill-disposition` check for the inventory/coverage contract. Read the approved inventory and disposition from explicit repository-relative inputs, verify uniqueness and exact set membership, verify that citations resolve to tracked paths and exact named Rust test definitions, print stable sorted per-set counts and return nonzero for omissions, unknown IDs, invalid or dangling citations and unresolved mechanical rows in completion mode. The command reads evidence and leaves documents unchanged. It does not treat the presence of a citation as proof that a behavior was exercised.

The planner derives each child from the approved set rows. Its card lists the owning Keeper item, owner, file and production entry point, exact write paths and one named passing and refusing Rust test per rule. Use `s5_<rule_id_in_snake_case>_admits_valid_input` and `s5_<rule_id_in_snake_case>_refuses_violation` when naming new tests. The concrete expanded names and their entry-point citations belong in the child cards before dispatch. Existing tests retain their true names. Each child moves the condition into its current production owner, points the skill wording to it and runs tests through the existing CI job. Add those child keys as actual Keeper dependencies of this parent.

## Reuse

Use the existing rule identifiers, first-set dispositions and `pg-policy` CLI conventions. Keep `tools/skill-rules.py` as the existing syntax linter. The coverage checker validates audit coverage and named tests, and does not port or duplicate the Python syntax grammar. Reuse the existing gates for rules already enforced.

## Tests

- `skill_disposition_reports_each_set_and_checks_complete_coverage` drives the real Rust binary with a four-set fixture containing code, card and retired outcomes. Compare stable totals and require refusal for an omitted mechanical row, a duplicate ID across sets, a pending row in completion mode and a rule outside the supplied audit.
- `skill_disposition_rejects_decorative_or_wrong_test_citations` drives the same command with an absent file, a test name present only in a comment, an incorrect set and an invalid decision pointer. Demonstrate an existing gate and its real Rust test fixture pass the coverage check.
- The card runs the same production check with `--complete --audit docs/skills/skill-rule-audit-s5.tsv --disposition docs/skills/rule-disposition-s5.tsv`. Completion mode fails if either authentic input is absent, an audited row is unaccounted for, a mechanical row lacks an enforcement or superseding decision, or a required child test citation is invalid.

## Open evidence for implementation

The planner must attach the approved revision and source digest, exact per-set rows and child cards with owners, entry points, write paths and expanded test names. Supply the numbered priority decision if one is recorded. S5 remains blocked for dispatch until the inputs are bound.

## Non-goals

The existing text linter owns grammar and formatting. Role cards own judgment, and each approved child owns its individual gate and runtime changes.

## Acceptance

Run the card's Rust target and the completion-mode check against the frozen S5 audit and disposition table. Record complete child test results by set. The spec is evidence-blocked for dispatch until the planner attaches the approved set inventory and exact child cards. Progress can be reported per set, but S5 closes only when every approved mechanical row has an exercised gate or an explicit superseding decision.
