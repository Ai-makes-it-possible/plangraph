# LE-TRAIN-PUSH-GUARD-VALIDATES-355-GRANT

- plan_source. Keeper item `plangraph:LE-TRAIN-PUSH-GUARD-VALIDATES-355-GRANT`, supplied batch digest.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `d8aefcf6d7fe33c34d99b1d571d71f2d24942148afa956ef039379c4c7b252c0`.
- tree SHA-256. `27af4ec144898f6e9af38cc7baadb79063e3ff6b540c7c9a859b8ecd0d09e9e3`.
- evidence_after_deploy. Record routing's fixture revision and sanitized allow and deny decisions for the same session and ref through both consumers.

## Objective

Resolve a rule 3.55 grant from routing's committed records with one Rust entry point for the guard and handoff checker.

## Decision sources

- Rule 3.55 (D-6356, router/DECISIONS.md:119) binds one grant to the exact lane ref, item key and owning session. It does not authorize force or a different ref. An applicable later GO ends the legacy grant. The D-6623 incident motivates enforcement and conveys no grant.
- D-7133 rule 3.124 and D-7149 retired routine per-PR GO. D-7266 and D-7267 use protected PR review and the merge queue. Do not wait for a per-PR GO that the current route never emits. Current queue work has no confirmed rule 3.55 successor lifecycle in the cited decisions. Deny bypass on queue work until routing publishes an explicit decision and fixture for its scope and termination. A valid later explicitly scoped terminal GO still ends a legacy grant. Missing lifecycle proof refuses.
- Use router-provided positive and negative grant, revocation and GO fixtures and a routing-confirmed fixture binding the grant's item and ref to its PR identity or pre-PR state. Treat receipt of those fixtures and the owner confirmation of queue-era grant termination as implementation inputs. If the current schema cannot prove identity or termination, refuse rather than infer from title text. The plangraph side reads the routing checkout's committed default-branch remote-tracking object, never its working log or command-supplied grant bytes. Refresh with the existing trusted routing resolver before enforcement, and refuse a missing, stale or unreachable authoritative snapshot.

## State and ownership

Routing owns the grant. Use one immutable committed read per decision and ordered records from that snapshot. Resolve one matching live grant and exactly one lifecycle binding. Reject malformed, duplicate live, contradictory or unidentified records affecting the request. Existing grants on legacy lanes require positive proof of the legacy lifecycle. Read-only decisions create no grant cache, lease or mutation.

## Call paths

Expose `plangraph push-grant check --ref REF --item KEY --session SESSION` through the main command dispatcher. The integration item owns Bash interception, destination analysis and the guard's authenticated session inputs. The command returns 0 only for an active match and prints a stable decision plus a refusal naming rule 3.55 and routing. Use a distinct nonzero outcome for unavailable authority. The routing handoff checker can call this command for its own already-identified lane, never a second parser.

## Reuse

Follow the committed log read in rust/plangraph-cli/src/state_shadow/local.rs::decisions using the existing scoped routing configuration. Place the evaluator in the pg-hook library and expose it through the existing plangraph-cli dependency. The frozen guard already has a check boundary at tools/hooks/bash_guard_rules.py::check_command. Keep guard installation and handoff-check wiring out of this evaluator write set.

## Tests

- `push_grant_matches_scoped_committed_row` drives the installed subcommand against routing-provided rows in a local fixture repository. Wrong ref, item or session and a worktree-only edit refuse. The same active row can permit a later decision for the same scope.
- `push_grant_refuses_terminal_or_unproven_lifecycle` exercises later matching legacy GO, unrelated GO, current queue termination, close, revoke, stale snapshot and malformed or ambiguous authority through the subcommand.

## Non-goals

Hook interception, grants for force pushes, changing GitHub merging rules and editing the routing checkout are outside scope.

## Acceptance

Run the card's command on fixtures supplied and confirmed by routing. Both consumers receive the same decisions for identical inputs. A missing confirmed contract or authority produces a refusal.
