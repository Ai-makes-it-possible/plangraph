# LE-TRAIN-PUSH-GUARD-VALIDATES-355-GRANT

- plan_source. Keeper item `plangraph:LE-TRAIN-PUSH-GUARD-VALIDATES-355-GRANT`, supplied batch digest.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `4481dc9644d1b89e904635b949436c75f7d8d0608407483371632f1de6240139`.
- tree SHA-256. `6c2cc6ade083efa88c0381eb453557675d972f57ea76f0457179ee149cae9515`.
- evidence_after_deploy. Record routing's pinned fixture revision and sanitized allow and deny decisions from the evaluator. Report separately whether any operational legacy binding is enabled.

## Objective

Resolve a rule 3.55 grant from routing's committed records with one Rust entry point for the guard and handoff checker.

## Decision sources

- Rule 3.55 (D-6356, router/DECISIONS.md:119) binds one grant to the exact ref, owning session and Keeper item, with no force and no other ref. D-6623 supplies incident evidence. Read grant and GO rows from `router/docs/decisions-log.md` in the committed routing main tree. Fixture and policy inspection pin `fd59ea8b8d8d4f272199c7eb8f1d57da8b69ae72`.
- Parse the Markdown table's decision ID, project and decision cells. Require the project cell to equal the configured project. After the parenthesized time prefix, recognize the anchored rule 3.55 grant prefix, comma-delimited ref, owner and singular lane-item fields and the recorded scope from D-6374 (ledger line 815). Require a full branch ref, literal session and qualified item. Treat the suffix after the scope as narrative. Refuse multi-item grant rows and batch prose without one exact qualified item. D-6377/D-6380 (lines 812 and 809) show a historical multi-item grant and a later GO explicitly naming its grant ID. D-6401 (line 788) is the ambiguous batch fixture. Pin sanitized field-equivalent Rust fixtures to these rows and do not parse unrelated prose as authority.
- Scan rows in their append order on routing main. A later positive GO with a PR and full GO-HEAD terminates a legacy grant when it explicitly cites that grant ID in its grant clause, or when its PR equals the trusted binding for that grant/ref/item. A NO GO does not terminate it. A pre-PR binding still terminates if a later GO names the grant ID. Ambiguous matches, unproved order, contradictory or duplicate IDs deny. Missing binding denies.
- Rule 3.124 (D-7133), D-7149, D-7266 and D-7267 retire routine per-PR GO for current queue work. The evaluator denies all queue-era bypass unless a subsequent routing rule expressly authorizes it and defines its termination. A binding must positively identify an authorized legacy lane. Branch prefix is insufficient.
- Introduce a host-owned config at `/etc/plangraph/push-grant.toml` on Unix, with no caller override. Strict TOML fields are `schema_version = 1`, absolute `data_repo`, `remote_url`, `project` and `legacy_bindings` entries with `grant_id`, `ref`, `item` and exactly one of `pr` or `pre_pr = true`. The file and parent must be root-owned, outside agent-writable roots, without group/world write. Missing, unreadable or unsupported configuration fails closed. Ship no live bindings.

## State and ownership

Routing owns the grant. Use one immutable committed read per decision and ordered records from that snapshot. Resolve one matching live grant and exactly one lifecycle binding. Reject malformed, duplicate live, contradictory or unidentified records affecting the request. Existing grants on legacy lanes require positive proof of the legacy lifecycle. Read-only decisions create no grant cache, lease or mutation.

## Call paths

Expose `plangraph push-grant check --ref REF --item KEY --session SESSION` via rust/plangraph-cli/src/main.rs::run and call the same pg-hook evaluator from the Bash guard. The command is read-only, and the guard integration owns verified session and item identity. A future handoff checker may call it through the same interface.

Implement `pg_worker_core::routing_log::CommittedLog::read` for bounded committed blob reads and `pg_worker_core::routing_log::resolve_live_main` for authorization. Verify that the configured origin equals the host-owned URL, and compare the live remote's exact `refs/heads/main` object with the local remote-tracking main object. Read the committed file by that object ID and reject a moved tip at readback. The per-call remote comparison is the freshness rule. Use one five-second total deadline and no cached authorization. A mismatch requires normal routing sync. No ref mutation in the hook.

Return 0 with `rule 3.55: grant active` for a scoped active match. Return 2 with `rule 3.55: push refused; ask routing for a scoped grant` plus a bounded denial code for policy refusal. Return 3 with `rule 3.55: routing authority unavailable; ask routing to verify the snapshot` on invalid/unavailable authority or deadline. Return 64 for CLI misuse. The hook maps every nonzero or invalid reply into its denial.

## Reuse

Extract committed ref/object/blob read primitives into rust/worker-core/src/routing_log.rs and export them from its lib.rs. Move the existing read in rust/plangraph-cli/src/state_shadow/local.rs::decisions onto the shared reader. Keep its private Config, history cursor and advisory word classifier local. Authorization uses the strict new host config and the typed parser in pg-hook. The collector's word-based match cannot confer authority.

## Tests

- `push_grant_matches_scoped_committed_row` drives the compiled subcommand with sanitized field-equivalent fixtures pinned to the routing revision above. Exercise a valid single-item fixture, wrong ref/item/session, working-file-only edits and a newer remote tip. Use local fixture Git repositories.
- `push_grant_refuses_terminal_or_unproven_lifecycle` covers a matching later GO, unrelated GO, NO GO, ambiguous and multi-item rows, queue binding, missing legacy binding and deadline. Assert the exit/message table. Rerun the state-shadow collector tests against the shared reader.

## Non-goals

Hook interception, grants for force pushes, changing GitHub merging rules and editing the routing checkout are outside scope.

## Acceptance

Run both card targets. The evaluator must reproduce the pinned results and refuse without fresh authority. Routing must approve any live legacy bindings before installation. Handoff-checker equality belongs to its future integration.
