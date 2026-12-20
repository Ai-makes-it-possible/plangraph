# IMPROVE-INVESTIGATION-RECORD

- plan_source: Keeper item `plangraph:IMPROVE-INVESTIGATION-RECORD` (Keeper digest and D-6677, router rules 0.2a and 3.76).
- base commit: `e75569ca3`.
- card SHA-256: `a689499cab09a0255e74949775b9fb12c0f9d505e05af7aaa0099a2523229885`.
- tree SHA-256: `85764fbcef6f97a290d8e3060ff78fa5e5ddb22531a9e9af65c93bbac53071b3`.
- evidence_after_deploy: Read back an investigation with no article and one with multiple links, one independently attested outcome and a refusal of self-certification.

## Objective

Give each improve-loop investigation one durable eligibility decision and one independently authorized terminal outcome.

## Decision sources

- The RT-OVERSIGHT-IMPROVE-LOOP owns start and abandonment. Prerequisites are the Wave M denominator items LAND-BUILD-TO-GREEN-TIMELINE, THROUGHPUT-TELEMETRY, LE-ATTEMPT-ROWS-MISSING-ON-MOST-SPAWN-PATHS and PIPELINE-BASELINE-S2-ATTEMPT-VIEWS, with S2 blocked by PIPELINE-BASELINE-S1-GITHUB-INGEST and CI-RED-CLASSIFIER-AUTOFIX. Read their installed data contracts before activation. Rule 0.2a requires design review before implementation. Rule 3.76 requires the evidence or experiment supporting the policy version. Reuse existing oversight and evidence boundaries (`rust/plangraph-cli/src/oversight/inbox.rs`, `rust/plangraph-cli/src/evidence/front_matter.rs`).
- One investigation row keyed by project and stable attempt ID. Store cell, frozen policy version, start time from Keeper, originating run ID and model family from the authenticated run principal, and one eligibility boolean plus reason code and denominator witness. A versioned policy supplied by the loop defines reason codes and eligibility from the measured pre-start facts. Replaying identical creation returns the same row; changed inputs for the same ID conflict. Missing measured inputs are recorded as ineligible with the explicit reason.
- A terminal outcome is improved, no effect, worse, inconclusive or abandoned. Abandoned is restricted to the originating run or a separately authorized operator recovery principal with a typed reason. For other outcomes, require a structured verdict from an independently bound reader run of another recorded family and linked evidence, or an evaluator principal scoped to the installed evaluator identity and build. The caller cannot supply its own role, family or build attestation. Store certainty in the verdict's versioned enum (low, medium, high) and its supporting evidence reference. Missing or unverifiable authority leaves the row open (`src/plangraph/keeper/auth.py::RunPrincipal`, `src/plangraph/keeper/auth.py::authenticate`, `rust/plangraph-cli/src/oversight/release.rs::process_reader_observation`).

## State and ownership

Keeper owns the sole persisted row. Start it before launching work with an idempotency key stable across retries of the same logical attempt. Link items and evidence article revisions using a separate relation unique by target and ID. Write original links while open. A later authorized reference to a terminal investigation may create a link without rewriting its outcome row. Terminal transition is a locked compare-and-set on the row. Store authenticated actor, verdict identity, time and certainty in the same transaction. Matching terminal replay returns the original result. A conflicting terminal payload is refused. A crash leaves a valid open row; the loop may abandon it or an independent evaluator may finish it. Existing articles without a known ID are readable and remain unlinked (`src/plangraph/keeper/store_support.py::_append`, `rust/plangraph-cli/src/evidence/front_matter.rs`).

## Call paths

Expose start/link/finish/show through the installed Keeper launcher using its existing authenticated store principal and project scope. Add a native request callback at the existing embedded server registration boundary and dispatch Rust CLI verbs to the same handler. Reuse the legacy server for authentication and connection ownership. Pass normalized typed inputs and the server principal, never caller-provided identity fields. Extend the existing Keeper migration procedure and schema readback with a versioned Rust registry layered after the immutable Python baseline. Run numbered native migrations under the same schema lock and ledger, and include their version in protected deploy checks. Future native Keeper extensions extend that registry. Avoid a second database or migration version namespace (`src/plangraph/keeper/schema_pg.py::MIGRATIONS`, `rust/plangraph-cli/src/land/keeper_schema.rs`, `rust/plangraph-cli/src/keeper_policy/refresh_preview/daemon.rs::serve`, `rust/plangraph-cli/src/keeper_policy/refresh_preview/python.rs`).

## Reuse

Add the call to the existing loop's attempt start and outcome boundaries, keeping its chosen cell and policy inputs. Preserve the current evidence article parser and link to its canonical revision. Supply authenticated show/list rows for later surface and metrics items.

## Tests

- `investigation_start_and_links_count_one_attempt` drives real service requests against migrated storage with a zero-article attempt, several link targets, exact retry and conflicting retry.
- `investigation_terminal_refuses_origin_same_family_and_untrusted_evaluator` drives valid and invalid principal types, a stale build, an unrelated reader verdict, valid independent outcomes and originating-run abandonment.
- `investigation_terminal_is_immutable_under_concurrent_finishes` races two verdicts over separate clients and verifies stable readback and untouched eligibility and start fields. Verify old schema upgrade and restart/replay through the installed launcher.

## Non-goals

Publishing the surface table, process metrics or next-target selection, imputing historical investigations, changing the eligibility denominator or duplicating the improvement loop.

## Acceptance

Run the integration suite with the standard disposable Postgres fixture. Require actual migration, same-path auth refusal and concurrent terminal tests. Obtain the protected migration/restart approval and record the readback before enabling the loop in production.
