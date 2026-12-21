# LE-CLOSE-MERGED-COUNTS-MERGED-OR-SUPERSEDED-LANES-AS-OPEN

- plan_source. Supplied keeper digest for `plangraph:LE-CLOSE-MERGED-COUNTS-MERGED-OR-SUPERSEDED-LANES-AS-OPEN`.
- base commit. `38e38aaee`.
- card SHA-256. db244069d73dc2fb71f562a0bbdeb34dc8d50779ce5a1620c59afdd292d3ab82
- tree SHA-256. e7a62d77f5bd021ac1610314a40ca1a2ffe4e913acc78a9e266b82a800319da7
- evidence_after_deploy. Preview and apply the historical NATIVE-CARGO-COMMAND-LEASE close under D-7110 if it is still eligible. Otherwise use a current authorized canary with ancestor and superseded lanes and record both classes.

## Objective

Classify each observed lane at merge close and block only on unmerged or unknown work.

## Decision sources

D-7110 is the historical GO and D-7111 specifies lane closure. `src/plangraph/keeper/context_sources.py::open_lanes` already removes reachable lane tips and verified closed PRs before returning blockers. It does not return a class or evaluate tree equivalence or keyed supersession. Extend the ancestry observation in `rust/plangraph-cli/src/keeper_policy/lane_ancestry.rs::codes` with immutable, repository-scoped proof.

### Open questions

- Q1. How should the pinned lane proof reach manual and automatic Keeper closes? Default: land the Rust lane-evidence port as a prerequisite and have both close paths consume its result. Alternative: first authorize a one-line bridge cutover in a separate item. Finalize the authoritative caller write paths before dispatch.
- Q2. Which history is sufficient for per-path supersession? Default: a later reachable exact-key commit actually changes that path, lies outside the lane’s ancestry, and the path has no later unattributed reversal. Alternative: require the later change on the named GO delivery itself.

The defaults below the choices are proposals for the driver. Confirm them before dispatch and update affected paths if the selected option changes the interface.

## State and ownership

Use a single pinned default tip, lane tip and merge base. First classify ancestor as merged. Then compare all paths changed by the lane, including old and new rename sides, modes, symlinks, submodules and absence. Byte-identical paths or complete exact-key replacement proofs yield superseded, with the proof kind recorded. One unmatched path is unmerged. Missing objects, shallow/ambiguous history, changed pins and incomplete observations stay unknown. Classify a local and remote copy with diverged heads separately before reducing by branch name. Revalidate snapshot identity under the close transaction.

## Call paths

Use the canonical lane enumeration for manual close (`src/plangraph/keeper/store_waiver.py:264`), the automatic branch (`src/plangraph/keeper/store_runs.py:542`), and the frozen refresh. Preserve existing exact-head closed-PR observations and include them as a separate disposition. Show the same classification in preview, close receipt and scheduled report. A Rust CLI report cannot replace the transaction's blocker check.

## Reuse

Extend `rust/plangraph-cli/src/keeper_policy/lane_ancestry.rs::codes` inside its existing module boundary and reuse the exact Plan-Item trailer contract. Pin the current default ref through the existing close/refresh path.

## Tests

- E1 · changed · `rust/plangraph-cli/tests/keeper_merge_refresh.rs` · `lane_proof_covers_ancestor_identical_and_same_item_supersession`. Exercise the native policy with real Git histories for ancestor, identical tree entries, keyed replacement, rename and deleted path cases. Assert lane name and class.
- B1 · changed · `rust/plangraph-cli/tests/merge_close.rs` · `close_uses_classified_lanes_and_refuses_unmerged_or_unknown`. Drive preview and apply against the production Keeper port fixture. Substitute an unrelated commit, mixed covered/uncovered paths and unreadable history. Assert refusal and no close event.

## Non-goals

Branch deletion, land-App provisioning, GO authority, and review and deploy proof stay under their existing contracts.

## Acceptance

Run the card’s `check_cmd` and require each named case to run and pass. Record the live evidence listed above.

Coordinate the shared manual and scheduled close output with the deploy-hold item. Preserve the merged-lane classification in the combined receipt.

Update the mapped reference docs and the capability entry, and add the item changelog fragment. Map new source in `docs-map.d/<fragment>.map`.
