# LE-DATA-REPO-NO-FILE-SIZE-CHECK

- plan_source. Supplied keeper digest for `plangraph:LE-DATA-REPO-NO-FILE-SIZE-CHECK`.
- base commit. `38e38aaee`.
- card SHA-256. 0f72b0ecd9b089d6457db186265728bc7fb14c85dcb530b0d7a2c5e9f83f5aaa
- tree SHA-256. 02753a9d4e228f26455dcdf6f708a54fd9098e8d49d6a67a9404367b5dfc4e2d
- evidence_after_deploy. Record the protected data-repo CI run on an authorized follow-up, with an accepted baseline shrink, a rejected growth example, and review evidence from a different model family.

## Objective

Publish a reusable Rust size ratchet for the active data-repo CI and schedule retirement of its oversized router sources.

## Decision sources

D-6507 is the incident decision. The data checkout’s router/DECISIONS.md:19 states an 800-line file cap; D-7161 raised the limit on plangraph main to 1000 within an explicitly bounded plangraph change. The data checkout’s router/DECISIONS.md:241 and DATA-NO-CODE-S2-FLEET-TOOLS direct migration of router code into plangraph. Extend the existing Rust file checker so the data ratchet needs no second implementation.

### Open questions

- Q1. Which data-repo ceiling governs? Default: retain the data rule’s 800 until routing explicitly extends D-7161 to that checkout. Alternative: apply 1000 to both if routing issues an amendment.
- Q2. How does protected data CI receive the gate? Default: after the Rust binary is published, authorize a separate data-repo card for its existing workflow and baseline. Alternative: fold the check into the approved S2 cutover and publish it in that data PR. The current spec batch has no authorization to edit workflows.
- Q3. How should the oversized Python tests be handled? Default: move their still-required behavior coverage into separate Rust test modules when the corresponding S2 callers are cut over; retire the legacy files under S2. Alternative: defer the split and hold the exact sizes in the shrink-only baseline until cutover.

The defaults below the choices are proposals for the driver. Confirm them before dispatch and update affected paths if the selected option changes the interface.

## State and ownership

The protected data root owns the versioned baseline, one accepted ceiling per over-cap path. Validate proposed changes using immutable base/head blobs. A recorded oversized path may shrink, and a deleted or compliant path drops out. Renames and additions follow the normal new-path rule. Refuse malformed, duplicate or upward baseline edits and preserve existing plangraph Rust writer limits.

## Call paths

Expose a read-only data-repo mode through the existing policy CLI; the executable reads the selected repo’s checked paths and explicit baseline. The paired data-repo card must name `.github/workflows/router-tests.yml` and the proposed baseline `router/file-size-baseline.toml`, or the approved equivalent. On the data base, `router/bin/resume-digest`, `router/bin/handoff-check`, `router/tests/test_resume_digest.py` and `router/tests/test_handoff_check.py` are legacy inputs to the S2 port. Resolve their Rust replacements in the S2 card before retiring them. Treat the external workflow and legacy retirement as prerequisites for the full live acceptance, outside this product card.

## Reuse

Reuse `rust/worker-core/src/writer_file_size.rs::check` internally and expose a public wrapper from the worker-core crate for pg-policy. Parameterize the scoped roots and baseline source without changing how existing callers resolve their policy.

## Tests

- E1 · new · `rust/pg-policy/tests/data_file_size.rs` · `data_file_size_policy_rejects_new_over_cap_files`. Invoke the real policy executable against a small Git fixture with a compliant control and an unlisted file above the selected cap.
- B1 · new · `rust/pg-policy/tests/data_file_size.rs` · `data_file_size_baseline_is_shrink_only`. Accept a baseline reduction and reject subsequent growth, an upward baseline edit and a rename attempting to inherit the previous path's exception.

## Non-goals

Do not trade away legacy regression assertions during the S2 port. Product file-size policy and data-repo CI authorization keep their existing owners.

## Acceptance

Run the card’s `check_cmd` and require each named case to run and pass. Record the live evidence listed above.

Update the mapped reference docs and the capability entry, and add the item changelog fragment. Map new source in `docs-map.d/<fragment>.map`.
