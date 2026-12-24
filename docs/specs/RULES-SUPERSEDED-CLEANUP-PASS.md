# RULES-SUPERSEDED-CLEANUP-PASS

- plan_source. keeper item plangraph:RULES-SUPERSEDED-CLEANUP-PASS. Source digest SHA-256 31f044c3e9dc7d9515e4ef79102c36769f4a436bbaaed49bdd06361ef816a8cd (of the item's block in the writer brief).
- base commit. 91f6ece84f1b16457aff367514f3404ef5641f70
- card SHA-256. 6726c4e62b5933addccfb6f69fd9c2e292934401274a667217e188cc538a4e67
- tree SHA-256. 049f75d391b718609d0b10b04b829a8da2ae76c03386a2571e8e667750f362b7
- evidence_after_deploy. `plangraph rules check --data-repo DIR` exits 0 with its printed size, and `og-memory project-rules --data-repo DIR --dry-run` reports `changes=0` after the timer ran.

## Dispatch prerequisites

- Held at dispatch false

## Objective

The rule file holds only text in force, every rule and decision has a status and a successor link, and code writes both into the memory graph on a timer.

## Decision sources

At the base: the rules are `router/DECISIONS.md` and the log `router/docs/decisions-log.md` of the private data repository; `tools/decisions_import.py` (`RULE_RE`, `HEADING_RE`) defines the rule grammar; `rust/og-memory` writes memory facts only and its approved schema has `Decision.status` with `superseded`, the edge `Supersedes` and `Rule` nodes, but no rule-to-decision edge. No code writes a status or an index.

Decided:

1. **Rule grammar** is that of the importer: `## ` headings, and rule lines at column 0 with a number such as `3.66` or `0.2a`, with continuation lines up to the next rule line or heading.
2. **Marking.** A line (after an optional list marker) starting `[superseded: D-<n>]` is a superseded clause, with its more indented lines. The same mark at the start of a rule line's text retires the whole rule. A decision is superseded when a later log row holds `Supersedes: D-<n>` as a whole token outside code.
3. `plangraph rules tidy --data-repo DIR` moves marked text to `router/DECISIONS-history.md` under its rule number. It never drops a byte of a marked clause.
4. `plangraph rules status --data-repo DIR [--write]` writes `router/decisions-status.tsv` with `id, status, superseded_by` for every rule and D-id. `decisions-index.tsv` is left alone: it grants operator authority and belongs to DECISIONS-INDEX.
5. `plangraph rules check --data-repo DIR [--max-bytes N]` exits 1 on marked text left in the rule file, a repeated rule number, a successor that does not exist, a stale status file or a size over N. The data repository's check calls it; N is set after the pass from the measured size.
6. **Projection.** `og-memory project-rules --data-repo DIR [--dry-run]` reads the three files at `origin/main` and writes: `Decision` status (matching slug `d-<n>`, else a title starting `D-<n>`, else a new `d-<n>`), `Supersedes` edges, and one `Rule` node `rule-<number>` per rule in force. It removes only `rule-<number>` nodes whose rule left force, and writes only differences. This item's request is the approval D-4743 asks for before status and `Supersedes` are tied; memory saved state does not change.
7. A systemd user timer runs it every hour on the keeper host.
8. **The pass itself** (marking, moving operator words to the D-rows, adding `Supersedes:` tokens to the rows that only say it in prose) is data work: a writer session in the data repository, reviewed by a second model family for lost in-force clauses. It follows this code and is not part of its pull request.

## Open points

- O1. May the shared graph get a new edge from `Rule` to `Decision`? Options: (a) add it to the approved schema and let the projection write it; (b) keep rule-to-decision links in the rule text only. Default: (b); nothing else waits.

## State and ownership

The data repository owns rules, log and history. The graph is a copy that the projection can rebuild.

## Call paths

- E1. `plangraph rules tidy` and `status`.
- E2. `plangraph rules check`.
- E3. `og-memory project-rules`, by hand or by its timer.

## Reuse

The importer's grammar, the token reading used for `Waives:` rows, `og_memory::transport_config`, `Http::mutate` with its graph-commit condition, `mock_transport.rs`.

## Tests

- X1. E1, changed. cargo target pg-worker-core::rules_book::tests::a_superseded_clause_leaves_the_rule_and_stands_in_history. Asserts B1's render without the clause, the clause in history and a second tidy changing nothing.
- X2. E1, changed. cargo target pg-worker-core::rules_book::tests::every_rule_and_decision_has_a_status_and_successor. Asserts B2's rows, including letter rules and tokens inside code.
- X3. E2, changed. cargo target plangraph-cli::rules_cmd::tests::check_refuses_marked_text_bad_successors_stale_status_and_size. Asserts B3's refusals and a clean pass.
- X4. E3, changed. cargo target og-memory::project_rules::tests::a_superseded_decision_is_marked_with_its_edge. Asserts B4's status, one edge and no second write.
- X5. E3, changed. cargo target og-memory::project_rules::tests::rule_nodes_equal_the_rules_in_force. Asserts B5's add and removal, and that other `Rule` nodes stay.

## Non-goals

No rewording of rules by code, no change to the RULE-* keeper items, the decisions store or `decisions-index.tsv`, and no Python change.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A rule renders without its superseded clause, which stands in history. | X1 |
| B2 | E1 | Each rule and D-id has a status and successor. | X2 |
| B3 | E2 | Left-over marks, bad links, stale status and oversize fail. | X3 |
| B4 | E3 | A superseded D-id is marked superseded with its edge. | X4 |
| B5 | E3 | The graph's numbered rule nodes equal the rules in force. | X5 |

The card's `check_cmd` passes. Live: `evidence_after_deploy`, the pass of point 8 with the size of the rule file before and after, and the count of searches in the rule file per session before and after (rule 3.76).
