# CI-CANCELLED-RUNS-BY-CAUSE

- plan_source. Supplied keeper digest for `plangraph:CI-CANCELLED-RUNS-BY-CAUSE`.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `833a0c492615294d9eb0eb7c45808d468ebfa69d2cc45c9e4b9efbc1f5b23097`.
- tree SHA-256. `227af12c258b7394f0b2aa53997fa14ef047e0ec9b2752c546e965d3a724c08f`.
- evidence_after_deploy. Attach the completed table and source queries in the keeper closing note. Record follow-up keys for verified non-push causes.

## Objective

Account for every cancelled historical land-branch CI attempt with a row and an evidence-backed cause or an explicit unknown.

## Decision sources

Scope is UTC 2026-11-21 19:00 inclusive through a frozen extraction time. The digest's counts are historical comparison points with different scopes. `.github/workflows/tests.yml:5` shows current event rules. Inspect the workflow at the historical run revision before interpreting concurrency. `rust/plangraph-cli/src/land/prior_ci.rs` demonstrates attempt-specific job reads. D-7267 makes this a historical train audit.

## State and ownership

The analyst owns a scratch export and the keeper closing note. Store raw API pages and the UTC extraction time with the exact read-only queries. Partition by creation time when necessary to avoid API result ceilings. Deduplicate runs by ID, enumerate attempts from 1 through the listed attempt even when the final attempt passed, and select attempts whose own conclusion is cancelled. Preserve errors and deleted data as coverage gaps. Capture a source for cancellation time or use null with the best observed bounds. Include run ID, attempt, workflow ID, event and action when observable, branch, full head, creation time, cancellation time, cause and evidence pointers.

## Call paths

Read repository Actions runs, exact attempts and attempt jobs. Join with PR head update and concurrency evidence. Classify newer push only with a linked PR head update and direct supersession evidence. Classify manual cancel, timeout or another cause only when an attributable source establishes it. A later run on the same branch is a candidate correlation. Keep ambiguous rows as unknown with the evidence examined. Reconcile totals by cause and report the separate trains 9–16 count with its own scope if those refs can be recovered.

## Reuse

Use the pagination and attempt identity conventions in `rust/plangraph-cli/src/ci_watch/github.rs::parse_pages` and `rust/plangraph-cli/src/land/prior_ci.rs::attempt_jobs`. The work is a one-off read-only analysis.

## Tests

Replay the extracted IDs against the presented table. Confirm that a cancelled first attempt followed by a green retry remains in the table, and that an ambiguous same-branch successor stays unknown.

## Non-goals

Workflow edits, cancellation changes, or any recurring collector.

## Acceptance

Run the card check on the JSON export and reconcile the full set of cancelled attempt identities against all successfully extracted pages. Put the human-readable table, provenance, totals, gaps and verified non-push follow-up items in the keeper closing note.
