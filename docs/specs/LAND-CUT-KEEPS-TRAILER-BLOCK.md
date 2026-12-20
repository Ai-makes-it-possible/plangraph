# Keep trailer integrity in plain and authorized landing cuts

plan_source: Keeper digest for plangraph:LAND-CUT-KEEPS-TRAILER-BLOCK and router/docs/decisions-log.md D-6864. Current landing policy D-7266 and D-7267.
base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a
card SHA-256: c019044cadc1bec05b7d54cc7989f2504c9b0e2094fa5f07e5c884eddccee4e8
tree SHA-256: 7fc0331245dbda7e62b9d34dc2c595693b4ef8a6ecdb7a8ebbecee813976b152
evidence_after_deploy: Record the checked range, pinned gate result and branch creation receipt for a plain cut, then repeat with an authorized grant after its producer is deployed.

## Objective

Use one cut and cut-check implementation that preserves trailer integrity and accepts gate-edit authority only from the authenticated pre-cut record.

## Decision sources

The plain cut is on this base (`rust/plangraph-cli/src/land/cut.rs::cut`, `::pick`, `cut_ref.rs::create`). It already uses an isolated checkout, picks without `-x`, removes legacy pick markers, inserts `Picked-From`, checks the pinned gate and creates the branch atomically. The historical description's freely supplied `--grants` file is superseded by the explicit refusal in `cut_gate.rs::reject_overrides` and the router-issued producer requirement in `docs/landing-train.md:435`. D-7266 keeps cuts within authorized PR/tranche preparation. Merge remains via the main queue.

D-6864 holds this parent and assigns the grant work to LAND-CUT-GRANT-RECORD-PRODUCER, LAND-CUT-CONSUME-PROTECTED-GRANTS and LAND-CUT-GRANT-TRUST-ROLLOUT. Keep those boundaries. Once those slices land and the parent's disposition is authorized, its remaining scope is cross-command acceptance on main. Use the producer's authenticated reader. A grant must attest the repository, pinned base, ordered single-parent source commits and protected path scopes. Compare the raw message and actual path changes against those fields. For cut-check require proven source identity, final diff and output binding. Existing `go_verify.rs::Grant` is an exact-head/path grant. Post-cut validation cannot issue pre-cut authority.

## State and ownership

The producer owns grants. The cutter owns only a detached scratch checkout until both preflight and final commit gate pass. Use the same pinned-base bytes for both checks. Preserve the current expected-absent branch transaction via `cut_ref.rs::create`. Refusal, gate failure, race and crash create no branch owned by a failed cut. Retain refusal evidence without editing the source message or competing ref.

## Call paths

The parent integration fixture calls both land-train verbs through the shipped CLI. Verify that the consumer uses the same validator for both, scans the entire message with the pinned gate's newline semantics, strips recognized pick markers and rejects an ungranted line even after a legacy pick paragraph. In the positive case require one approved occurrence of each D-id inside the existing trailer block. Verify the gate checks the amended range before publication. The fixture's grant comes from the producer contract. Missing authority must still refuse any protected path or Gate-Edit.

## Reuse

Reuse the public command and the producer's fixture interface. The Rust consumer uses `rust/plangraph-cli/src/land/cut_gate.rs::scan_commit`, `::py_lines`, `::check_pinned`, Git trailer machinery in `rust/plangraph-cli/src/land/cut.rs::pick` and the atomic reference helper.

## Tests

- Keep the plain-cut and pinned gate fixtures, including failure before ref creation and hidden source Gate-Edit.
- `authorized_cut_inserts_approved_gate_edit_and_keeps_existing_trailers` drives the command with a genuine fixture receipt from the producer contract. Assert exact Picked-From and Gate-Edit trailers, successful pinned cut-check and atomic branch creation. The base refuses all grants.
- `grant_mismatch_refuses_before_publication` drives both commands with a changed base, source order, path scope or hidden extra D-id. Assert the corresponding refusal and no branch creation. Include a competing branch and verify its head is preserved.

## Non-goals

The existing plain cutter, producer, grant consumer, protected policy and trust rollout are owned by their existing slices.

## Acceptance

Run the card command. While the grant producer is absent, validate main's plain-cut behaviour with the existing fixtures and keep the grant portion blocked. The full item passes only when an issued pre-cut record is accepted by both normal cut and cut-check paths and the negative controls retain the fail-closed branch behaviour.
