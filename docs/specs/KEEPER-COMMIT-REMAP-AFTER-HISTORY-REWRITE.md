# KEEPER-COMMIT-REMAP-AFTER-HISTORY-REWRITE

- plan_source: Keeper item `plangraph:KEEPER-COMMIT-REMAP-AFTER-HISTORY-REWRITE` (Keeper digest and landed Rust GO-reader slice in PR #1480).
- base commit: `e75569ca3`.
- card SHA-256: `5e1dbfeb29336ac9eee3a61addad3c567487c13e9b3f22d996583f84ce9d03ca`.
- tree SHA-256: `6d1a42723d3e063c87ac1b41b5757db4a5060caf6b1b7234124e4ff08e910316`.
- evidence_after_deploy: Record an approved map digest and per-project dry-run counts and verify the same historical evidence remains auditable and evaluates against the rewritten default branch.

## Objective

Translate historical commit references consistently when Keeper evaluates evidence after an approved repository rewrite.

## Decision sources

The pinned base already has project-scoped `Aliases` in Rust GO, finish and migration readers. Its storage checks whether `commit_aliases` exists and reads old/new pairs. The legacy evidence floor and PR verifier still ask the Git adapter to resolve raw stored commits. Extend the existing table and resolver rather than introducing another alias policy (`rust/plangraph-cli/src/keeper_commit_map.rs::Aliases`, `rust/plangraph-cli/src/keeper_commit_map/storage.rs::read`, `src/plangraph/keeper/evidence_floor.py::check_floor`, `src/plangraph/keeper/evidence_pr.py::validate_merge`).

The admin verb accepts an explicit project and filter-repo commit-map, computes its SHA-256 content digest for audit and validates the entire candidate before mutation. Require a full object name of the configured Git object format, reject duplicate sources with conflicting targets, malformed lines and cycles, and retain the all-zero mapped target as a removed commit. Resolve chains to their final target. Nonzero replacement objects must exist in the designated rewritten repository in the commit object's role. Identity mapping is a no-op. Ref names and project names never use the alias lookup. A recorded object with no entry is checked as-is and reported missing if unavailable. Foreign project aliases cannot change it (`rust/plangraph-cli/src/keeper_commit_map.rs::Aliases::required`, `src/plangraph/keeper/evidence_git.py::GitAdapter`).

## State and ownership

Admin authorization and project scope come from the installed Keeper session principal. Use the native migration registry specified by IMPROVE-INVESTIGATION-RECORD. Register the existing storage contract with append-only import receipts and alias rows keyed by project, old SHA and source digest. Snapshot and validate existing and proposed rows inside the serialized project import transaction. Idempotent retries of the same digest return the existing receipt, while a conflict aborts fully. Dry run uses an equivalent read-only snapshot and reports mapped, removed, missing and already reachable references plus evidence identifiers. Preserve the original evidence bytes, source records, GO receipts and audited decisions. No lower-level verifier may treat a mapped SHA as a new CI attestation when a pre-rewrite CI proof needs its original identity.

## Call paths

The admin CLI submits to the authenticated installed service or invokes the same local admin transaction through its existing deployment reader. Expose counts and source digest in the receipt. Perform translation at the shared typed Git operand boundary before commit existence, resolve, ancestry, first-parent, path and trailer operations. Port the SHA-bearing Git adapter operations in `evidence_git.py` to the native adapter and replace their binding with one Rust invocation line under D-7207. Keep Python floor and PR callers on that existing adapter identity. Resolve both commit operands of ancestry queries, and leave ref arguments untouched. Read aliases once per project per evidence evaluation. CI provenance continues to use historical run IDs and original receipt identities, with resolved commits used for comparisons against repository observations. Return a named removed-object refusal and an explicit alias-unavailable refusal for broken configured storage instead of guessing (`src/plangraph/keeper/evidence_git.py::resolve_commit`, `src/plangraph/keeper/evidence_floor.py::check_floor`, `src/plangraph/keeper/evidence_pr.py::validate_merge`, `rust/plangraph-cli/src/land/finish.rs`).

## Reuse

Reuse `Aliases::from_pairs`, `Aliases::same`, the configured project repository mapping, current evidence models and the existing protected migration approval. The existing GO and finish readers ingest the same append-only store.

## Tests

- `commit_map_preview_reports_every_evidence_reference_without_mutation` drives the admin verb with a mapped commit, chain, removal, absent commit, identity row and mixed-project evidence. Check untouched raw evidence once applied.
- `commit_map_import_refuses_conflict_and_is_idempotent` drives authenticated import including reader denial, duplicate import, malformed data, sparse alias chains and simultaneous conflicting imports.
- `commit_map_preserves_evidence_floor_pr_and_go_proof` verifies historical evidence through real Keeper evidence endpoints and native GO/finish readers over a miniature rewritten Git repository. Include a changed tree that must still fail existing evidence checks, an unavailable target, and unaffiliated project rows.

## Non-goals

Executing the rewrite or force push, rewriting evidence or forge receipts, fabricating CI proof or changing use of Git object IDs.

## Acceptance

Run the card suite against fixture repositories and the standard Keeper migration test database. Before the separate rewrite, complete a dry run on its proposed map and get dispositions for every missing or removed required reference.
