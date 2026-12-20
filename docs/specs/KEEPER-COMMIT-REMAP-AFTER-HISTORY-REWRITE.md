# KEEPER-COMMIT-REMAP-AFTER-HISTORY-REWRITE

- plan_source: Keeper item `plangraph:KEEPER-COMMIT-REMAP-AFTER-HISTORY-REWRITE` (Keeper digest and landed Rust GO-reader slice in PR #1480).
- base commit: `e75569ca3`.
- card SHA-256: `4311a9735c5c5d97f3bac2bdb5762173cd232593fa1064bae9919bc90e9d261c`.
- tree SHA-256: `604b43cfeb624f3540ec0f85a63faecaf1d11eeeed65bc0d1ddb7a3cb83ef814`.
- evidence_after_deploy: Record an approved map digest and per-project dry-run counts and verify the same historical evidence remains auditable and evaluates against the rewritten default branch.

## Objective

Translate historical commit references consistently when Keeper evaluates evidence after an approved repository rewrite.

## Decision sources

The pinned base already has project-scoped `Aliases` in Rust GO, finish and migration readers. Its storage checks whether `commit_aliases` exists and reads old/new pairs. The legacy evidence floor and PR verifier still ask the Git adapter to resolve raw stored commits. Extend the existing table and resolver rather than introducing another alias policy (`rust/plangraph-cli/src/keeper_commit_map.rs::Aliases`, `rust/plangraph-cli/src/keeper_commit_map/storage.rs::read`, `src/plangraph/keeper/evidence_floor.py::check_floor`, `src/plangraph/keeper/evidence_pr.py::validate_merge`).

The admin verb accepts an explicit project and filter-repo commit-map, computes its SHA-256 content digest for audit and validates the entire candidate before mutation. Read the storage format with `git rev-parse --show-object-format=storage` in the designated rewritten repository before parsing. Require 40 hexadecimal characters for sha1 or 64 for sha256 in each map column, including the format-length all-zero marker for removal. Refuse unknown formats and map rows of the wrong length. Preserve the evidence contract's supported repository formats and refuse activating an alias map if a configured verifier cannot read its format. Also reject duplicate sources with conflicting targets, malformed lines and cycles, and retain the all-zero mapped target as a removed commit. Resolve chains to their final target. Nonzero replacement objects must exist in the designated rewritten repository in the commit object's role. Identity mapping is a no-op. Ref names and project names never use the alias lookup. A recorded object with no entry is checked as-is and reported missing if unavailable. Foreign project aliases cannot change it (`rust/plangraph-cli/src/keeper_commit_map.rs::Aliases::required`, `src/plangraph/keeper/evidence_git.py::GitAdapter`).

## State and ownership

Admin authorization and project scope come from the installed Keeper session principal. Land IMPROVE-INVESTIGATION-RECORD first. Extend its native registry with the next numbered migration step for commit maps. Register the existing storage contract with append-only import receipts and alias rows keyed by project, old SHA and source digest. Snapshot and validate existing and proposed rows inside the serialized project import transaction. Idempotent retries of the same digest return the existing receipt, while a conflict aborts fully. Dry run uses an equivalent read-only snapshot and reports mapped, removed, missing and already reachable references plus evidence identifiers. Preserve the original evidence bytes, source records, GO receipts and audited decisions. No lower-level verifier may treat a mapped SHA as a new CI attestation when a pre-rewrite CI proof needs its original identity.

## Call paths

The admin CLI submits to the authenticated installed service or invokes the same local admin transaction through its existing deployment reader. Expose counts and source digest in the receipt. Keep the Python module export named `GitAdapter` with the same constructor and virtual method signatures used by `evidence.py`, `cli_check.py`, `planner/phase_finish.py` and standalone callers. Port the full class to a native Rust adapter behind a Python-callable binding. Ship the Rust binding with the Keeper Python installation and replace the old class body with one line calling the native factory for the exported class. Keep the module-level helpers `_stdout`, `valid_ref`, `trailer_lines`, `trailer_entries`, `delivery_revert`, `plan_items`, `parse_trailers`, `is_first_parent_merge` and `LegacyCommitVerifier`; the latter two already call the adapter. Port and delegate the module-level `resolve_commit` through the same adapter binding so it shares validation. Register both exported names in that one binding line.

For native operands translate commits in `_commit_object`, `commit_exists`, `resolve_commit`, `is_ancestor`, `is_ancestor_of_main`, `two_parent_merge_subject`, `merge_proof_fields`, `merge_commit_of`, `trailers`, `changed_paths`, `_name_status`, `_on_first_parent_chain`, `_train_deploy_changes`, `deploy_changes`, `deploy_part_changes`, `_deploy_work`, `changelog_only_edit`, `_writer_trailer`, `merge_plan_items`, `writer_trailers`, `commit_times` and `commit_time`. When a method takes a ref, preserve its ref semantics. Translate each explicitly typed commit in ranges, parent expressions or diffs before constructing Git argv. Port `scan_projects`, `repo_path`, `repo_ref`, `__repr__`, `_run`, `_fetch_remote`, `_maybe_fetch`, `head_sha` and `ref_commit` unchanged in public semantics, including configured Git, clock and fetch timing, error behavior, and mixed ref/commit handling in callers of `_run`. Resolve ref-valued fields and object-valued fields separately. Never use Git option or path strings as alias keys.

Open a per-thread native alias snapshot lazily on the first operation for a project and share it across every adapter call in one evidence evaluation. The installed service binds that scope at the entry to add, reverify and close evidence handlers before any adapter reads. Close the scope with the request, including refusals. Wrap standalone CLI check and phase-finish operations in the same factory-provided scoped invocation. An unscoped adapter call uses a single-call snapshot. Do not carry alias state across requests or let a configured project fall back to an empty alias graph on a storage error. CI provenance continues to use historical run IDs and original receipt identities, with resolved commits used for comparisons against repository observations. Return a named removed-object refusal and an explicit alias-unavailable refusal for broken configured storage instead of guessing (`src/plangraph/keeper/evidence_git.py::resolve_commit`, `src/plangraph/keeper/evidence_floor.py::check_floor`, `src/plangraph/keeper/evidence_pr.py::validate_merge`, `rust/plangraph-cli/src/land/finish.rs`).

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

## Review r1 muse

PATH. The spec enumerates ported and retained operations, preserves the native binding under the existing class identity, and scopes alias reads across evidence calls. SCOPE. The registry is extended after its predecessor. SOURCE. The configured checkout's Git storage-format readback determines object-name length.
