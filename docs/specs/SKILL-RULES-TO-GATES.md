# SKILL-RULES-TO-GATES

- plan_source: Supplied Keeper digest for `plangraph:SKILL-RULES-TO-GATES`; pipeline plan S5 and owner decision D-w in the Keeper digest; D-7207, D-7253 and D-7267.
- base commit: `e75569ca387213a86155c6c1a8727b4f225d4b9a`
- card SHA-256: 1c06f270a007650342395b1e195978e885ee523e07f51a3c4ce8f7a75f9106ae
- tree SHA-256: 51bff6cc000272852a761c62c80aefdb58c2f59ffe102c697fdc5a22341939fd
- evidence_after_deploy: Publish the set-by-set disposition totals and one blocked production-path fixture with its corresponding valid case for every new gate. Retain the audit revision and gate test names in the disposition table.

## Objective

Convert the approved mechanical skill rules in S5 sets 2–5 into exercised production gates and track the disposition of every audited rule.

## Decision sources

- S5's audit counts 2,453 classified rules and 1,526 text-only rules. Those are sample totals for the audit revision and do not establish which rules are still active at the pinned main. Owner decision D-w raises S5 to P10. The supplied digest names sets 2–5 but contains no list of their rule IDs, source locations, or classifications. At the pinned base `docs/skills/rule-disposition.md:7` has the first rewrite table and `:106` lists its known gaps. The fixed-size first-set test `tests/test_skill_rule_disposition.py::test_table_has_88_unique_ids` must stay green. `tools/skill-rules.py::check_files` validates rule text and source syntax, while `tools/preflight.py:768` invokes the text linter. Neither enforces the audited behavior.
- Before dispatch, the planner retrieves the approved audit for sets 2–5 and its source revision, and incorporates the exact set/ID/owner/entrypoint/test/write path rows into four child cards or dependency-closed owner slices. This parent owns coverage and the shared check only. It remains incomplete while the audit is unavailable or any mechanical child row lacks a proved disposition. The first-set gaps do not stand in for the missing sets.
- Use confirmed current policy when an audited rule moved or was amended. D-7267 replaces the alpha and beta flow with independent batch PRs, queue admission and delta review. Rules of judgment stay on cards, and superseded rules point to their decisions. D-7253 keeps skill-only changes on the fast path. Gate changes require the recorded gate authority before implementation. D-7207 governs any Python-owned rule that must move.

## State and ownership

The pinned S5 audit owns the inventory of original rule IDs and set membership. The existing disposition document remains its human entry point. The companion table contains one row per stable audit rule ID, with source revision/path, set, current disposition, owner entry point, test citation or decision, and any child key. Use statuses `pending`, `code`, `card` and `retired`. A `code` row points to one real production gate and at least one test driving that gate. Existing enforcement can satisfy it after a failing-case fixture demonstrates the same boundary. A `card` row names the role and why judgment is required. A `retired` row names the newer rule or removal decision. Keep original fixed-count table rows in place and link to the companion table outside that table. A coherent partial set is visible as pending and cannot satisfy parent closure.

## Call paths

Add one `pg-policy --skill-disposition` check for the inventory/coverage contract. Read the approved inventory and disposition from explicit repository-relative inputs, verify uniqueness and exact set membership, verify that citations resolve to tracked paths and exact named Rust test definitions, print stable sorted per-set counts and return nonzero for omissions, unknown IDs, invalid or dangling citations and unresolved mechanical rows in completion mode. The command reads evidence and leaves documents unchanged. It does not treat the presence of a citation as proof that a behavior was exercised.

Each child moves an active mechanical condition into its existing production owner and adds a Rust test through the public command or API. Cover passing and refused inputs, including ordinary user paths. Update that rule's skill wording to point to the enforcement and record the paired test once. Use the owner's existing CI job to run the Rust tests. Any necessary caller or policy change belongs in the child card's exact write set. The parent check verifies its documentation against those child results.

## Reuse

Use the existing rule identifiers, first-set dispositions and `pg-policy` CLI conventions. Keep `tools/skill-rules.py` as the existing syntax linter. The coverage checker validates audit coverage and named tests, and does not port or duplicate the Python syntax grammar. Reuse the existing gates for rules already enforced.

## Tests

- `skill_disposition_reports_each_set_and_checks_complete_coverage` drives the real Rust binary with a four-set fixture containing code, card and retired outcomes. Compare stable totals and require refusal for an omitted mechanical row, a duplicate ID across sets, a pending row in completion mode and a rule outside the supplied audit.
- `skill_disposition_rejects_decorative_or_wrong_test_citations` drives the same command with an absent file, a test name present only in a comment, an incorrect set and an invalid decision pointer. Demonstrate an existing gate and its real Rust test fixture pass the coverage check.
- Each child fixture exercises its production refusal and normal admission. Confirm the first-set current table structure still passes after links are added and keep the inventory check in the existing Rust suite.

## Non-goals

The existing text linter owns grammar and formatting. Role cards own judgment, and each approved child owns its individual gate and runtime changes.

## Acceptance

Run the card's Rust target and the completion-mode check against the frozen S5 audit and disposition table. Record complete child test results by set. The spec is evidence-blocked for dispatch until the planner attaches the approved set inventory and exact child cards. Progress can be reported per set, but S5 closes only when every approved mechanical row has an exercised gate or an explicit superseding decision.
