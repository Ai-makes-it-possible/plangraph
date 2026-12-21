# LE-CLOSE-MERGED-COUNTS-MERGED-OR-SUPERSEDED-LANES-AS-OPEN

- plan_source. Supplied keeper digest for `plangraph:LE-CLOSE-MERGED-COUNTS-MERGED-OR-SUPERSEDED-LANES-AS-OPEN`.
- base commit. `38e38aaee`.
- card SHA-256. 85c573f854b0494a0e868820c0bc509262bdc9d13171dabd21ab0596b42443b0
- tree SHA-256. 4204b2ae03e2392e439f247b8fa8a71f71accc577c98a21a386ce0a3db500f1c
- evidence_after_deploy. Preview and apply the historical NATIVE-CARGO-COMMAND-LEASE close under D-7110 if it is still eligible. Otherwise use a current authorized canary with ancestor and superseded lanes and record both classes.

## Objective

Classify each observed lane at merge close and block only on unmerged or unknown work.

## Decision sources

D-7110 is the historical merge authorization. D-7111 specifies lane classification. Base `src/plangraph/keeper/context_sources.py::open_lanes` already removes reachable tips and verified closed PRs. Keep the raw Git ancestry 0/1/unknown contract of `rust/plangraph-cli/src/keeper_policy/lane_ancestry.rs::codes`. Carry merge/supersession classes in a distinct per-item observation keyed by repository, item, lane tip and pinned default tip. A later reachable commit must carry the exact item trailer and actually replace each differing path. Require a later commit outside the lane history and no intervening unattributed reversal.

## State and ownership

Use a single pinned default tip, lane tip and merge base. First classify ancestor as merged. Then compare all paths changed by the lane, including old and new rename sides, modes, symlinks, submodules and absence. Byte-identical paths or complete exact-key replacement proofs yield superseded, with the proof kind recorded. One unmatched path is unmerged. Missing objects, shallow/ambiguous history, changed pins and incomplete observations stay unknown. Classify a local and remote copy with diverged heads separately before reducing by branch name. Revalidate snapshot identity under the close transaction.

## Call paths

Install a Rust-backed classifier on the shared lane observation used by `src/plangraph/keeper/store_waiver.py:263`, `src/plangraph/keeper/store_runs.py:541` and show. Bind it from the installed daemon ready hook and from the native preview session. Preserve the Python callers’ list-or-unknown compatibility through the callback and retain typed classifications separately in the scan/close response. Warm the per-item proof and hosted closed-PR results in `rust/plangraph-cli/src/keeper_policy/refresh_preview/lanes.rs::warm` and `rust/plangraph-cli/src/keeper_policy/refresh_observations.rs::observe`. Keep the raw ancestry memo for its existing consumers. Frozen apply reads the exact matching proof or refuses unknown. Project classes and reasons through the frozen report and scheduled/text rendering. The close guard itself consumes the filtered blocker list before recording done.

## Reuse

Reuse the exact Git refs and lane enumeration semantics of `src/plangraph/keeper/context_sources.py::open_lanes`. Reuse the same-module ancestry and trailer readers and its existing authenticated daemon and preview binding. Keep closed-PR observation independent of Git equivalence.

## Tests

- E1 · new · `rust/plangraph-cli/tests/keeper_lane_classification.rs` · `lane_proof_covers_ancestor_identical_and_same_item_supersession`. Drive real Git histories through the native lane policy. Assert ancestor, byte equality, keyed replacement, rename and deletion classes, and unchanged raw 0/1 memo semantics.
- B1 · new · `rust/plangraph-cli/tests/keeper_lane_classification.rs` · `close_uses_classified_lanes_and_refuses_unmerged_or_unknown`. Drive installed authenticated manual and frozen automatic close, plus scheduled readback. Verify mixed real work and unreadable history refuse and that pinned ancestor/superseded rows classify in the close receipt.

## Non-goals

Branch deletion, land-App provisioning, GO authority, and review and deploy proof stay under their existing contracts.

## Acceptance

Run the card check against Git fixtures and the installed daemon for manual close and frozen automatic apply, and check the scheduled report. Coordinate the shared Rust daemon and report files with the deploy-hold and reconcile work.

Update mapped reference docs and the capability entry, and add the item changelog fragment. Map new source in `docs-map.d/<fragment>.map`.
