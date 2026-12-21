# LE-DATA-REPO-NO-FILE-SIZE-CHECK

- plan_source. Supplied keeper digest for `plangraph:LE-DATA-REPO-NO-FILE-SIZE-CHECK`.
- base commit. `38e38aaee`.
- card SHA-256. 636c84c6f73a8b9d4d05430c59fa47920c77234f78170caf066dae10832d471a
- tree SHA-256. 43e3d8dbea4e9f8e0522b1033610ecca78710e916a8c8665dd58dd99ded6a605
- evidence_after_deploy. Record the protected data-repo CI run on an authorized follow-up, with an accepted baseline shrink, a rejected growth example, and review evidence from a different model family.

## Objective

Publish a reusable Rust size ratchet for the active data-repo CI and schedule retirement of its oversized router sources.

## Decision sources

D-6507 is the incident decision. The data checkout’s router/DECISIONS.md:19 gives a cap of 800 source lines. D-7161 changed plangraph main's limit to 1000 in its own policy scope. Keep 800 for data under this design until an explicit extension of D-7161. The data checkout's router/DECISIONS.md:241 and DATA-NO-CODE-S2-FLEET-TOOLS own migration of the legacy files. The data check shares the file measurement and ratchet implementation with the product check, with a distinct source of inputs.

## State and ownership

Use repo-relative `.filesize-baseline` at the data checkout root, with one `path count` decimal entry per line and the existing blank/comment grammar (`rust/worker-core/src/writer_file_size.rs::baseline`). Allow an initial protected, separately reviewed bootstrap matching base blob line counts for extant over-cap files only. After bootstrap use the pinned base tree's budget as the maximum and require a new count equal to the measured head blob on every still-over-cap path. Remove entries at deletion or when the path falls at or below 800. An added or renamed-in path is treated as new. Refuse malformed, duplicate, out-of-scope, raised, stale or missing entries. Preserve product mode's allow file, vendor and suffix exclusions. Data mode covers every tracked regular text blob below `router/`, including vendor-like directory names and JSON, lock and SVG text, with the existing binary detection only. Data mode has no allow-list override.

## Call paths

Expose `pg-policy --check-data-file-size --repo DIR --base REV --head REV` via the public worker-core API. Resolve both to immutable commits before reading. Enumerate tracked blobs from the two pinned trees and read by object ID, including their baseline blobs. Ignore untracked or dirty worktree contents. Refuse an unreadable required blob with an explicit nonzero result. Compare on exact path without rename inheritance. Keep the existing product writer entry's changed-only checkout, cap and exception behavior. The separate data rollout card owns its existing `.github/workflows/router-tests.yml` and root `.filesize-baseline`; it invokes the published Rust policy binary against the protected CI base and tested head. DATA-NO-CODE-S2-FLEET-TOOLS retains ownership of the Python test and utility retirement and ports verified coverage into split Rust modules.

## Reuse

Factor the pure count, baseline parse and ratchet logic out of `rust/worker-core/src/writer_file_size.rs::check` and expose a narrow public wrapper via its existing owner `rust/worker-core/src/writer_result.rs` and crate export. Use two input adapters, one from the product checkout and one from committed data blobs. Product calling behavior retains its head and working-tree contracts.

## Tests

- E1 · new · `rust/pg-policy/tests/data_file_size.rs` · `data_file_size_uses_pin_and_rejects_new_over_cap_blobs`. Run the policy CLI against committed records at 800 and 801, a dirty unrelated checkout and exempt-looking data paths. Verify coverage of the immutable head and rejection of new over-cap text.
- B1 · new · `rust/pg-policy/tests/data_file_size.rs` · `data_file_size_baseline_is_shrink_only_and_drops_resolved_paths`. Accept valid shrink and required removal for deleted or compliant paths. Reject growth, raised or malformed entries, stale resolved entries, new exemptions and rename inheritance.
- X1 · changed · `rust/worker-core/src/writer_file_size_tests.rs` · `finalize_file_size_exemptions_and_decode_fixtures`. Extend this existing product fixture to show the shared engine still honors the product allow/path/suffix exclusions and distinct content decoding. Keep the existing checkout-pin behavior.

## Non-goals

Do not trade away legacy regression assertions during the S2 port. Product file-size policy and data-repo CI authorization keep their existing owners.

## Acceptance

Run the card check and the existing product-mode size fixture. The data CI rollout needs its separately reviewed bootstrap and write set before it can be dispatched. Keep the S2 legacy retirement question open until its Rust callers and tests are verified.

Update mapped reference docs and the capability entry, and add the item changelog fragment. Map new source in `docs-map.d/<fragment>.map`.
