# RULES-SUPERSEDED-CLEANUP-PASS

- plan_source. keeper item plangraph:RULES-SUPERSEDED-CLEANUP-PASS. Source digest SHA-256 31f044c3e9dc7d9515e4ef79102c36769f4a436bbaaed49bdd06361ef816a8cd (of the item's block in the writer brief).
- base commit. 91f6ece84f1b16457aff367514f3404ef5641f70
- card SHA-256. ec633315cbd977f0be6f19bed17f852b22fe46a84285be2705505c2de38c6ca9
- tree SHA-256. b083e9c8da2754393263ceb9deada950492c2b90b6a4406153cd5959bd78537d
- evidence_after_deploy. `plangraph rules check --data-repo DIR` exits 0 with its printed size, and `og-memory project-rules --data-repo DIR --dry-run` reports `changes=0` after the timer ran, with as many `router-rule-` nodes in the graph as the status file has rules in force.

## Dispatch prerequisites

- Held at dispatch false

## Objective

The rule file holds only text in force, every rule and decision has a status and a successor link, and code writes both into the memory graph on a timer.

## Decision sources

At the base: the rules are `router/DECISIONS.md` and the log `router/docs/decisions-log.md` of the private data repository; `tools/decisions_import.py` (`RULE_RE`, `HEADING_RE`) defines the rule grammar; `rust/og-memory` writes memory facts only and its approved schema has `Decision.status` with `superseded`, the edge `Supersedes` and `Rule` nodes, but no rule-to-decision edge. No code writes a status or an index.

Decided:

1. **Rule grammar** is that of the importer's `parse_rules`: a rule starts on a column 0 line that matches `RULE_RE` (a number such as `3.66` or `0.2a`, bare or inside `**`) and runs to the next such line or heading of level one to six (`HEADING_RE`). As in `parse_rules`, a group heading is not a rule: a one-line bold title (at most a parenthesis after it), without tag or D-id, whose number has lettered sub-rules (`3.6` over `3.6a`). It stays in place and gets no status row and no graph node. `rules_book` is a `pub mod` of `worker-core`, so `og-memory` reads with it too.
2. **Marking.** A line (after an optional list marker) starting `[superseded: D-<n>]` is a superseded clause, with its more indented lines. The same mark at the start of a rule line's text retires the whole rule. A decision is superseded when a row with a higher number holds `Supersedes: D-<n>` as a whole token outside code. Rows are read from all `router/docs/decisions-log*.md`, so an archived one counts.
3. `plangraph rules tidy --data-repo DIR` moves marked text to `router/DECISIONS-history.md`, one entry per block: a line `<!-- moved rule=<number> part=rule|clause by=D-<n> sha256=<of the block> -->`, the block's bytes, `<!-- end -->`. It holds a lock beside the rule file, writes the history whole first (`atomic.rs`), appending only entries whose rule and hash it lacks, then writes the rule file whole. A stop between the two leaves the text in both, and the next run finishes without a second copy.
4. `plangraph rules status --data-repo DIR [--write]` writes `router/decisions-status.tsv` with `id, status, superseded_by` for every rule and D-id. A rule is `active`; `partial` when it stands in the rule file and history holds a clause of it; `retired` when history holds it as `part=rule`, with `by` as successor. A decision is `accepted` or `superseded`. `decisions-index.tsv` is left alone: it grants operator authority and belongs to DECISIONS-INDEX.
5. `plangraph rules check --data-repo DIR [--max-bytes N]` exits 1 on marked text left in the rule file, a repeated or re-used retired rule number, a successor that does not exist, a stale status file or a size over N. The data repository's check calls it; N is set after the pass from the measured size.
6. **Projection.** `og-memory project-rules --data-repo DIR [--dry-run]` takes a local lock, fetches, resolves `origin/main` once and reads every file at that commit. It owns exactly the nodes `Rule` `router-rule-<number>` (severity `must`: a rule in force binds) and, for status, `Decision` `d-<n>`: it adds or removes `router-rule-` nodes to equal the rules in force, sets `status` and `Supersedes` edges on `d-<n>`, creating a missing one, and writes only differences, conditional on the graph commit it read; a conflict is read again once, then exit 1. It writes no node of another slug; it lists `Decision` nodes titled `D-<n>` under another slug and other `Rule` nodes for the operator.
7. **Approval.** Tying `Decision.status` to `Supersedes` needs the separate approval of `docs/og-memory-contract.md` (O4). Status and edges are written only when `PROJECT_RULES_STATUS_APPROVAL=D-<n>` names a row of the log that approves it; else only rule nodes are written and the run says so. Memory saved state does not change.
8. **Timer.** A systemd user timer runs it every hour on the keeper host, registered in `deploy/manifest.toml` (`hosts = ["keeper"]`, `env_files = ["og-memory.env"]`, which holds `PLANGRAPH_DECISIONS_REPO`); `first_run` starts the service and reads the pinned commit in its journal.
9. **The pass itself** (marking, and new D-rows that carry operator words and `Supersedes:` tokens, since rows are never edited) is data work: a writer session in the data repository, reviewed by a second model family for lost in-force clauses. It follows this code and is not part of its pull request.

## Open points

- O1. May the shared graph get a new edge from `Rule` to `Decision`? Options: (a) add it to the approved schema and let the projection write it; (b) keep rule-to-decision links in the rule text only. Default: (b); nothing else waits.

## State and ownership

The data repository owns rules, log and history. The graph is a copy that the projection can rebuild.

## Open for the implementer

Read the slugs of the `Decision` nodes already in the graph. Default: own exactly `d-<n>` and report the rest.

## Call paths

- E1. `plangraph rules tidy` and `status`.
- E2. `plangraph rules check`.
- E3. `og-memory project-rules`, by hand or by its timer.

## Reuse

The importer's grammar, the token reading used for `Waives:` rows, `atomic.rs`, `og_memory::transport_config`, `Http::mutate` with its graph-commit condition, `mock_transport.rs`.

## Tests

- X1. E1, changed. cargo target pg-worker-core::rules_book::tests::a_superseded_clause_leaves_the_rule_and_stands_in_history. Asserts B1's render without the clause, the clause in history, a second tidy changing nothing and, after a stop between the two writes, one copy; and that a retired rule numbered in `**` before a `#` or `###` heading takes none of that section.
- X2. E1, changed. cargo target pg-worker-core::rules_book::tests::every_rule_and_decision_has_a_status_and_successor. Asserts B2's rows, including letter rules, no row for a group heading over them, tokens inside code, a whole rule moved to history and an archived row.
- X3. E2, changed. cargo target plangraph-cli::rules_cmd::tests::check_refuses_marked_text_bad_successors_stale_status_and_size. Asserts B3's refusals and a clean pass after a whole rule was moved.
- X4. E3, changed. cargo target og-memory::project_rules::tests::a_superseded_decision_is_marked_with_its_edge. Asserts B4's status, one edge, no second write and no status write without the approval.
- X5. E3, changed. cargo target og-memory::project_rules::tests::rule_nodes_equal_the_rules_in_force. Asserts B5's add and removal, no node for a group heading, that look-alike `Rule` and `Decision` nodes stay, and a competing graph commit.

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

The card's `check_cmd` passes. Live: the owner's approval row, the foreign nodes of the dry run retired by the operator, `evidence_after_deploy`, the pass of point 9 with the size of the rule file before and after, and the count of searches in the rule file per session before and after (rule 3.76).
